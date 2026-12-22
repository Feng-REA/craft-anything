//! Object files (`.o`, `.obj`, kernel modules), which aren't linked into a program yet. Every
//! section of an ELF or COFF one starts at address 0, and code and data hold placeholders where an
//! address goes. Here each section gets addresses of its own, and the relocations say what the
//! linker would write into the placeholders. The file's bytes stay as they are.

use crate::binary::{Binary, Format, ImportSlot, MAX_IMPORTS, MAX_SECTIONS};
use object::{Object, ObjectSection, ObjectSymbol, RelocationEncoding, RelocationFlags, RelocationKind, RelocationTarget, SectionIndex, SymbolSection};
use object::{elf, macho, pe};
use std::collections::HashMap;

/// Most relocations worked out in one file.
pub(crate) const MAX_FIXUPS: usize = 4_000_000;

/// What to say where `Binary::addresses_are_ours`.
pub const ADDRESSES_ARE_OURS: &str = "this file isn't linked into a program yet, so nothing in it has a final address: this app gave each section a range of its own, in file order. Other tools may count from the start of each section instead";

/// No section starts closer than this behind another, not even behind an empty one, so that an address
/// a little outside of one isn't in the next.
const GAP: u64 = 8;

/// A field of the code or data that the linker fills in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fixup {
    pub addr: u64,
    /// The whole field with the address filled in, little-endian.
    pub value: u64,
    /// Bytes of the field.
    pub width: u32,
    pub holds: Holds,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Holds {
    /// We can't tell what goes there.
    Unknown,
    Address,
    Distance,
}

impl Fixup {
    pub fn end(&self) -> u64 {
        self.addr.saturating_add(u64::from(self.width))
    }
}

/// Where a section of the file went.
pub(crate) struct Place {
    /// What to add to the addresses the file gives in the section.
    pub shift: u64,
    start: u64,
    size: u64,
}

impl Place {
    /// Is `addr`, with up to 4 bytes of the instruction behind the field still to add, surely not in
    /// another section?
    fn is_near(&self, addr: u64) -> bool {
        addr.wrapping_sub(self.start).wrapping_add(GAP) < self.size.saturating_add(2 * GAP - 4)
    }
}

/// How a field holds an address.
#[derive(Clone, Copy)]
enum Field {
    /// The address, in 4 or 8 bytes.
    Address(u8),
    /// The address, in 4 bytes that the processor widens to 8 by their sign.
    Signed,
    /// The distance from the field, in 4 bytes.
    Distance,
    /// The distance in an arm64 `b` or `bl`.
    Branch,
}

/// The field a relocation is for, and whether it wants the address of a pointer to the symbol.
fn field(arch: object::Architecture, r: &object::Relocation) -> Option<(Field, bool)> {
    use RelocationEncoding as Encoding;
    let (arm64, x64) = (arch == object::Architecture::Aarch64, arch == object::Architecture::X86_64);
    Some(match (r.flags(), r.kind(), r.encoding(), r.size()) {
        (RelocationFlags::Elf { r_type: elf::R_X86_64_GOTPCRELX | elf::R_X86_64_REX_GOTPCRELX }, ..) if x64 => (Field::Distance, true),
        // A tail call, which `object` doesn't know.
        (RelocationFlags::Elf { r_type: elf::R_AARCH64_JUMP26 }, ..) if arm64 => (Field::Branch, false),
        (RelocationFlags::MachO { r_type: macho::ARM64_RELOC_BRANCH26, .. }, ..) if arm64 => (Field::Branch, false),
        (RelocationFlags::Coff { typ: pe::IMAGE_REL_ARM64_BRANCH26 }, ..) if arm64 => (Field::Branch, false),
        (_, RelocationKind::Relative | RelocationKind::PltRelative, Encoding::AArch64Call, _) => (Field::Branch, false),
        (_, RelocationKind::Absolute, Encoding::X86Signed, 32) => (Field::Signed, false),
        (_, RelocationKind::Absolute, Encoding::Generic, size @ (32 | 64)) => (Field::Address(size / 8), false),
        (_, kind, Encoding::Generic | Encoding::X86RipRelative | Encoding::X86RipRelativeMovq | Encoding::X86Branch, 32) => match kind {
            RelocationKind::Relative | RelocationKind::PltRelative => (Field::Distance, false),
            RelocationKind::GotRelative => (Field::Distance, true),
            _ => return None,
        },
        _ => return None,
    })
}

impl Field {
    fn width(self) -> u8 {
        if let Field::Address(width) = self { width } else { 4 }
    }

    /// The offset from the symbol that the placeholder holds, in formats that keep it there.
    fn addend(self, raw: u64) -> i64 {
        match self {
            Field::Address(8) => raw as i64,
            Field::Address(_) | Field::Signed | Field::Distance => i64::from(raw as u32 as i32),
            Field::Branch => i64::from(((raw as u32) << 6) as i32 >> 4),
        }
    }

    /// The field at `at` with `target` filled in; `None` when it doesn't fit.
    fn fill(self, raw: u64, at: u64, target: u64) -> Option<u64> {
        let distance = target.wrapping_sub(at) as i64;
        Some(match self {
            Field::Address(8) => target,
            Field::Address(_) => u64::from(u32::try_from(target).ok()?),
            Field::Signed => u64::from(i32::try_from(target).ok()? as u32),
            Field::Distance => u64::from(i32::try_from(distance).ok()? as u32),
            Field::Branch => {
                let near = i32::try_from(distance).ok().filter(|d| d % 4 == 0 && d.unsigned_abs() < 1 << 27)?;
                raw & 0xfc00_0000 | u64::from((near >> 2) as u32 & 0x03ff_ffff)
            }
        })
    }
}

/// Give each loaded section of an ELF or COFF object file addresses of its own, in file order.
pub(crate) fn place_sections(file: &object::File<'_>, b: &mut Binary) -> HashMap<SectionIndex, Place> {
    let mut moved = HashMap::new();
    if !b.addresses_are_ours() {
        return moved;
    }
    let last = if b.bits == 32 { u64::from(u32::MAX) } else { u64::MAX };
    let mut next = 0u64;
    for (section, kept) in file.sections().zip(&mut b.sections).filter(|(_, kept)| kept.alloc) {
        let start = next.checked_next_multiple_of(section.align().clamp(16, 1 << 16));
        let Some((start, end)) = start.and_then(|start| Some((start, start.checked_add(kept.size).filter(|end| *end < last)?))) else {
            b.warnings.push(format!("section {} claims more bytes than there are addresses, so it has none", kept.name));
            kept.alloc = false;
            continue;
        };
        moved.insert(section.index(), Place { shift: start.wrapping_sub(section.address()), start, size: kept.size });
        kept.addr = start;
        next = end.saturating_add(GAP);
    }
    if file.sections().nth(MAX_SECTIONS).is_some() {
        b.sections_truncated = true;
        b.warnings.push(format!("the file has more than {MAX_SECTIONS} sections; the functions and data in the rest aren't shown"));
    }
    moved
}

/// Work out what goes into the placeholders. A symbol of another file gets an address behind the
/// last section, so that a call to it leads somewhere that can be named. `most`: relocations to read.
pub(crate) fn read_fixups(most: usize, file_size: usize, file: &object::File<'_>, moved: &HashMap<SectionIndex, Place>, b: &mut Binary) {
    if b.kind != "relocatable" {
        return;
    }
    let mut outside = Outside { next: b.address_range().map_or(0, |(_, end)| end).saturating_add(32) & !15, places: HashMap::new(), name_room: file_size };
    let mut read = 0usize;
    'sections: for (section, kept) in file.sections().zip(&b.sections).filter(|(_, kept)| kept.alloc && kept.kind != "debug") {
        let bytes = section.data().unwrap_or(&[]);
        for (offset, r) in section.relocations() {
            if read == most {
                b.relocations_truncated = true;
                b.warnings.push(format!("only the first {most} relocations were worked out; calls and references after them may be missing or wrong"));
                break 'sections;
            }
            read += 1;
            let Some(addr) = kept.addr.checked_add(offset) else { continue };
            // One for a place outside of its section says nothing about what we have there.
            let Some(room) = kept.size.checked_sub(offset).filter(|room| *room > 0) else { continue };
            // A place in the image or in a section, as unwind tables have them, is no address.
            if !kept.exec && matches!(r.kind(), RelocationKind::ImageOffset | RelocationKind::SectionOffset | RelocationKind::SectionIndex) {
                continue;
            }
            let known = field(file.architecture(), &r).filter(|_| b.little_endian).and_then(|(field, through_pointer)| {
                let at = usize::try_from(offset).ok()?;
                let width = field.width();
                let raw = bytes.get(at..at.checked_add(usize::from(width))?)?.iter().rev().fold(0, |v, &byte| v << 8 | u64::from(byte));
                let held = if r.has_implicit_addend() { field.addend(raw) } else { 0 };
                let holds = if matches!(field, Field::Address(_) | Field::Signed) { Holds::Address } else { Holds::Distance };
                // x86 code counts from the end of the instruction, which is 4 bytes behind the field's
                // start or a little more. In data a distance can be from anywhere.
                let behind = if kept.exec && matches!(field, Field::Distance) { 4 } else { 0 };
                let goes_to = |target: u64| target.wrapping_add_signed(r.addend()).wrapping_add_signed(held);
                let target = match r.target() {
                    RelocationTarget::Symbol(index) => {
                        let symbol = file.symbol_by_index(index).ok()?;
                        match symbol.section() {
                            SymbolSection::Undefined | SymbolSection::Common => {
                                // A place further on could be what we gave to the next symbol.
                                let start = if b.format == Format::Coff { held == 0 } else { goes_to(behind) == 0 };
                                if !start {
                                    return None;
                                }
                                outside.place(&symbol, through_pointer, b.format, &mut b.import_slots)?
                            }
                            // The linker makes the pointer to a symbol of this file; there is none yet.
                            _ if through_pointer => return None,
                            SymbolSection::Section(_) if b.format == Format::MachO => symbol.address(),
                            SymbolSection::Section(section) => {
                                let place = moved.get(&section)?;
                                let target = symbol.address().wrapping_add(place.shift);
                                if (kept.exec || holds == Holds::Address) && !place.is_near(goes_to(target).wrapping_add(behind)) {
                                    return None;
                                }
                                target
                            }
                            _ => return None,
                        }
                    }
                    // Mach-O: the field already leads to the right place of the file.
                    RelocationTarget::Section(_) if b.format == Format::MachO => return Some(Fixup { addr, value: raw, width: width.into(), holds }),
                    _ => return None,
                };
                Some(Fixup { addr, value: field.fill(raw, addr, goes_to(target))?, width: width.into(), holds })
            });
            // Most fields have 4 bytes.
            let width = if r.size() == 0 { 4 } else { u32::from(r.size()).div_ceil(8) };
            let width = u32::try_from(room).map_or(width, |room| width.min(room));
            b.fixups.push(known.unwrap_or(Fixup { addr, value: 0, width, holds: Holds::Unknown }));
        }
    }
    b.fixups.sort_by_key(|f| f.addr);
    // Several relocations for one field make a sum (a difference of two symbols) that we don't, and
    // fields that overlap make no sense.
    b.fixups.dedup_by(|next, kept| {
        let overlap = next.addr < kept.end();
        if overlap {
            kept.width = u32::try_from(next.end().max(kept.end()) - kept.addr).unwrap_or(u32::MAX);
            kept.holds = Holds::Unknown;
        }
        overlap
    });
}

/// Addresses for what isn't in the file.
struct Outside {
    next: u64,
    /// By symbol, and whether it's the pointer to it.
    places: HashMap<(object::SymbolIndex, bool), u64>,
    /// Bytes left for names.
    name_room: usize,
}

impl Outside {
    fn place(&mut self, symbol: &object::Symbol<'_, '_>, pointer: bool, format: Format, slots: &mut Vec<ImportSlot>) -> Option<u64> {
        let key = (symbol.index(), pointer);
        if let Some(&addr) = self.places.get(&key) {
            return Some(addr);
        }
        if self.name_room == 0 || self.places.len() >= MAX_IMPORTS {
            return None;
        }
        let addr = self.next;
        let name = symbol.name().ok().filter(|n| !n.is_empty())?;
        self.name_room = self.name_room.saturating_sub(name.len());
        self.next = addr.checked_add(16)?;
        self.places.insert(key, addr);
        // Windows code reaches a DLL's function through a pointer with a name of its own.
        let dll = name.strip_prefix("__imp_").filter(|_| format == Format::Coff);
        let kind = if pointer || dll.is_some() { "slot" } else { "external" };
        slots.push(ImportSlot { addr, name: dll.unwrap_or(name).into(), library: None, kind });
        Some(addr)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_anything_testkit::object_file::two_functions;

    #[test]
    fn relocations_that_are_left_unread_are_said_to_be() {
        let bytes = two_functions(["ext", "alpha"]);
        let file = object::File::parse(&*bytes).unwrap();
        for (most, left_out) in [(2, false), (1, true)] {
            let mut b = crate::parse_binary(&bytes).unwrap();
            let moved = place_sections(&file, &mut b);
            read_fixups(most, bytes.len(), &file, &moved, &mut b);
            assert_eq!(b.relocations_truncated, left_out, "{most}");
        }
    }
}
