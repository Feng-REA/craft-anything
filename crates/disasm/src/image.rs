//! An executable image: the parsed container plus its bytes, with address-level reads and
//! instruction decoding.

use crate::DisasmError;
use crate::decode::{Flow, Insn, Kind, Mode, Op, UNRESOLVED, decode, displacement, undecoded};
use craft_anything_formats::relocatable::{Fixup, Holds};
use craft_anything_formats::{Arch, Binary, Format, SymbolKind};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct Image {
    pub bin: Binary,
    pub data: Arc<[u8]>,
    /// Decoding mode; `None` when the architecture isn't supported by the built-in decoder.
    pub mode: Option<Mode>,
}

/// Select the built-in decoding mode for `bin`. Entryless ARM images (such as `.so` shared
/// libraries) inspect distinct executable function symbols, exports, and function starts so Thumb
/// libraries (`addr & 1 == 1`) are not decoded as 32-bit A32 code.
pub fn mode_for(bin: &Binary) -> Option<Mode> {
    match bin.arch {
        Arch::X86_16 => Some(Mode::X16),
        Arch::X86 => Some(Mode::X32),
        Arch::X86_64 => Some(Mode::X64),
        Arch::Aarch64 => Some(Mode::A64),
        Arch::Arm => match bin.entry {
            Some(e) if e & 1 == 1 => Some(Mode::T32),
            Some(_) => Some(Mode::A32),
            None => {
                let mut seen = BTreeMap::new();
                let mut count = |addr: u64| {
                    let clean = addr & !1;
                    if addr != 0 && bin.is_exec(clean) {
                        if addr & 1 == 1 {
                            seen.insert(clean, true);
                        } else if addr & 3 == 0 {
                            seen.entry(clean).or_insert(false);
                        }
                    }
                };
                for s in &bin.symbols {
                    if s.defined && s.kind == SymbolKind::Function {
                        count(s.addr);
                    }
                }
                for e in &bin.exports {
                    count(e.addr);
                }
                for &f in &bin.function_starts {
                    count(f);
                }
                let thumb = seen.values().filter(|&&is_thumb| is_thumb).count();
                let arm = seen.len().saturating_sub(thumb);
                Some(if thumb > arm { Mode::T32 } else { Mode::A32 })
            }
        },
        Arch::Other => None,
    }
}

impl Image {
    /// Parse any supported container.
    pub fn parse(data: Arc<[u8]>) -> Result<Image, DisasmError> {
        let bin = craft_anything_formats::parse_binary(&data).map_err(DisasmError::Format)?;
        Ok(Image::from_binary(data, bin))
    }

    pub fn from_binary(data: Arc<[u8]>, bin: Binary) -> Image {
        let mode = mode_for(&bin);
        Image { bin, data, mode }
    }

    /// A DOS .COM program (16-bit, loaded at 0x100).
    pub fn dos_com(data: Arc<[u8]>) -> Result<Image, DisasmError> {
        let bin = craft_anything_formats::dos::com_binary(&data).map_err(DisasmError::Format)?;
        Ok(Image::from_binary(data, bin))
    }

    /// Raw machine code for `arch`, loaded at `base`.
    pub fn raw(data: Arc<[u8]>, arch: Arch, base: u64) -> Image {
        let bin = Binary::raw(arch, base, data.len() as u64, 0);
        Image::from_binary(data, bin)
    }

    pub fn format(&self) -> Format {
        self.bin.format
    }

    /// Whether its x86-64 code passes arguments as Windows does, which the object files for it do too.
    pub fn windows_calls(&self) -> bool {
        matches!(self.bin.format, Format::Pe | Format::Coff)
    }

    /// File-backed bytes at `va` (never crossing the end of the section).
    pub fn read(&self, va: u64, len: usize) -> Option<&[u8]> {
        self.bin.read(&self.data, va, len)
    }

    /// As `read`, with the addresses in an object file's code and data filled in as far as we know them.
    pub fn read_linked(&self, va: u64, len: usize) -> Option<Cow<'_, [u8]>> {
        let bytes = self.read(va, len)?;
        let fixups = self.bin.fixups_in(va, len);
        if fixups.is_empty() {
            return Some(Cow::Borrowed(bytes));
        }
        let mut linked = bytes.to_vec();
        for f in fixups.iter().filter(|f| f.holds != Holds::Unknown) {
            for (at, filled) in (f.addr..f.end()).zip(f.value.to_le_bytes()) {
                if let Some(byte) = at.checked_sub(va).and_then(|i| linked.get_mut(i as usize)) {
                    *byte = filled;
                }
            }
        }
        Some(Cow::Owned(linked))
    }

    /// The pointer stored at `va`. In an object file only a relocation makes one, and it can be 0.
    pub fn pointer_at(&self, va: u64) -> Option<u64> {
        if self.bin.kind == "relocatable" { self.address_at(va, self.pointer_size()) } else { self.bin.read_ptr(&self.data, va) }
    }

    /// The address a relocation of an object file puts into the `width` bytes at `va`.
    pub fn address_at(&self, va: u64, width: u64) -> Option<u64> {
        let whole = |f: &&Fixup| f.holds == Holds::Address && f.addr == va && u64::from(f.width) == width;
        self.bin.fixups_in(va, 1).first().filter(whole).map(|f| f.value)
    }

    /// Is an address missing in these bytes that we can't tell?
    pub fn is_unresolved(&self, va: u64, len: usize) -> bool {
        self.bin.fixups_in(va, len).iter().any(|f| f.holds == Holds::Unknown)
    }

    pub fn is_exec(&self, va: u64) -> bool {
        self.bin.is_exec(va)
    }

    pub fn is_mapped(&self, va: u64) -> bool {
        self.bin.is_mapped(va)
    }

    /// Decode the instruction at `va`. An ARM instruction the decoder doesn't know is one of
    /// [`crate::Kind::Undecoded`], which keeps its place.
    pub fn decode(&self, va: u64, fmt: bool) -> Option<Insn> {
        let mode = self.mode?;
        let bytes = self.read_linked(va, mode.max_insn_len())?;
        let mut insn = decode(mode, &bytes, va, fmt).or_else(|| undecoded(mode, &bytes, va))?;
        if self.bin.kind == "relocatable" {
            self.check_addresses(&mut insn);
        }
        Some(insn)
    }

    /// In an object file a number is an address only where a relocation says so, and what we can't
    /// fill in is no address either.
    fn check_addresses(&self, insn: &mut Insn) {
        let (start, end, len) = (insn.addr, insn.end(), insn.len as usize);
        let fixups = self.bin.fixups_in(start, len);
        // An x86 instruction can have two numbers: the one of its memory operand, and an immediate behind it.
        let x86 = self.mode.and_then(|mode| displacement(mode, &self.read_linked(start, len)?));
        let behind = x86.map(|(size, _)| start.saturating_add(size as u64));
        let operand = |f: &Fixup| behind.is_none_or(|behind| f.addr < behind);
        let immediate = |f: &Fixup| behind.is_none_or(|behind| f.end() > behind);
        // One that reaches from the first into the second is for neither.
        let both = |f: &Fixup| behind.is_some() && operand(f) && immediate(f);
        let unknown: Vec<_> = fixups.iter().filter(|f| f.holds == Holds::Unknown || f.addr < start || f.end() > end || both(f)).collect();
        // The assembler fills in a branch only inside of its section. Any other needs a relocation: without
        // one it leads to whatever our addresses put there.
        let astray = match insn.flow {
            Flow::Call { target } | Flow::Jump { target } | Flow::Cond { target } if fixups.is_empty() => {
                self.bin.section_at(start).is_some_and(|s| target.wrapping_sub(s.addr) >= s.size)
            }
            _ => false,
        };
        if astray {
            hide_addresses(insn, false, true);
        } else if !unknown.is_empty() {
            hide_addresses(insn, unknown.iter().any(|f| operand(f)), unknown.iter().any(|f| immediate(f)));
        }
        if let Some((_, near)) = x86 {
            // An operand that counts from the instruction has the distance in it.
            let given = |a: u64| fixups.iter().any(|f| f.holds == Holds::Address && f.value == a && operand(f));
            for op in &mut insn.ops {
                if let Op::Mem(m) = op
                    && m.addr.take_if(|a| !near && !given(*a)).is_some()
                    && let Flow::IndirectCall { slot } | Flow::IndirectJump { slot } = &mut insn.flow
                {
                    *slot = None;
                }
            }
            let address = fixups.iter().find(|f| f.holds == Holds::Address && immediate(f)).map(|f| f.value);
            let of = |op: &Op| match op {
                Op::Mem(m) => m.addr,
                Op::Imm(v) => address.filter(|&a| a == *v as u64 || a == u64::from(*v as u32)),
                _ => None,
            };
            insn.refs = insn.ops.iter().filter_map(of).collect();
        }
    }

    pub fn pointer_size(&self) -> u64 {
        if self.bin.bits == 64 {
            8
        } else if self.bin.bits == 16 {
            2
        } else {
            4
        }
    }
}

/// Say `UNRESOLVED` where the instruction has a placeholder for an address: in its memory `operand`, in
/// its `immediate`, or as the target of a branch.
fn hide_addresses(insn: &mut Insn, operand: bool, immediate: bool) {
    insn.refs.clear();
    let text = &mut insn.operands;
    for op in &mut insn.ops {
        match op {
            Op::Mem(m) if operand => {
                let registers = m.base.is_some() || m.index.is_some();
                let base = m.base.take().map_or(UNRESOLVED.into(), |base| format!("{base} + {UNRESOLVED}"));
                let placeholder = std::mem::take(&mut m.disp) != 0;
                (m.addr, m.base) = (None, Some(base));
                if let (Some(from), Some(to)) = (text.find('['), text.rfind(']')) {
                    if registers {
                        // `[rdi+0x10]`, `[x8, #0x10]`
                        let number = text.get(..to).filter(|_| placeholder).and_then(|t| t.rfind(", #").or_else(|| t.rfind(['+', '-'])));
                        text.replace_range(number.unwrap_or(to).max(from + 1)..to, &format!(" + {UNRESOLVED}"));
                    } else {
                        text.replace_range(from + 1..to.max(from + 1), UNRESOLVED);
                    }
                }
            }
            Op::Imm(_) if !immediate => {}
            Op::Addr(_) | Op::Imm(_) => {
                *op = Op::Reg(UNRESOLVED.into());
                if !text.is_empty() {
                    text.truncate(text.rfind(", ").map_or(0, |comma| comma + 2));
                    text.push_str(UNRESOLVED);
                }
            }
            _ => {}
        }
    }
    insn.flow = match insn.flow {
        Flow::Call { .. } | Flow::IndirectCall { .. } => Flow::IndirectCall { slot: None },
        Flow::Jump { .. } | Flow::IndirectJump { .. } => Flow::IndirectJump { slot: None },
        Flow::Cond { .. } => Flow::Next,
        other => other,
    };
    if matches!(insn.kind, Kind::Adr | Kind::Adrp) {
        insn.kind = Kind::Other;
    }
}
