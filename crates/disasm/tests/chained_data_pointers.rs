//! Tables of functions and texts in a current Mach-O image hold packed pointers
//! (`LC_DYLD_CHAINED_FIXUPS`); the references made from them are found all the same.

use craft_anything_disasm::{Image, Limits, NoControl, Program, XrefKind};
use craft_anything_testkit::{HELLO, MACHO_BASE, MACHO_TEXT_OFF, macho_fat, macho64, mutations, x64};
use std::sync::Arc;

const TABLE: usize = 0x1200;
const PAYLOAD: usize = 0x1800;
const TOP: u64 = 1 << 63;
const BIT_62: u64 = 1 << 62;
const HELPER: u64 = MACHO_TEXT_OFF + x64::HELPER;

fn put(data: &mut [u8], offset: usize, bytes: &[u8]) {
    data[offset..offset + bytes.len()].copy_from_slice(bytes);
}

/// `macho64()` with these words in its data and one chain that starts at the first.
fn chained(pointer_format: u16, words: &[u64]) -> Vec<u8> {
    let mut data = macho64();
    for (i, word) in words.iter().enumerate() {
        put(&mut data, TABLE + i * 8, &word.to_le_bytes());
    }
    // Header, then the starts: four segments, of which only the third (__DATA) has pointers.
    let mut payload: Vec<u8> = [0u32, 28, 0, 0, 0, 1, 0, 4, 0, 0, 20, 0, 24].iter().flat_map(|word| word.to_le_bytes()).collect();
    payload.extend_from_slice(&0x1000u16.to_le_bytes());
    payload.extend_from_slice(&pointer_format.to_le_bytes());
    payload.extend_from_slice(&0x1000u64.to_le_bytes());
    payload.extend_from_slice(&[0; 4]);
    payload.extend_from_slice(&1u16.to_le_bytes());
    payload.extend_from_slice(&(TABLE as u16 - 0x1000).to_le_bytes());
    // Not part of the starts, but it would read as one more page, without pointers.
    payload.extend_from_slice(&[0xff; 2]);
    put(&mut data, PAYLOAD, &payload);
    // One more load command.
    let word = |o: usize| u32::from_le_bytes(data[o..o + 4].try_into().unwrap());
    let (count, size) = (word(16), word(20));
    put(&mut data, 16, &(count + 1).to_le_bytes());
    put(&mut data, 20, &(size + 16).to_le_bytes());
    let command = [0x8000_0034, 16, PAYLOAD as u32, payload.len() as u32].map(u32::to_le_bytes).concat();
    put(&mut data, 32 + size as usize, &command);
    data
}

fn analyze(data: Vec<u8>) -> Program {
    let image = Image::parse(Arc::from(data)).unwrap();
    Program::analyze(&image, &Limits::default(), &NoControl).unwrap()
}

/// Where the data refers to this address.
fn from_data(program: &Program, to: u64, kind: XrefKind) -> Vec<u64> {
    let refs = program.xrefs_to.get(&to).map(Vec::as_slice).unwrap_or_default();
    refs.iter().filter(|x| x.kind == kind && x.from >= MACHO_BASE + 0x1000).map(|x| x.from).collect()
}

fn incomplete(program: &Program) -> bool {
    program.limitations.iter().any(|(code, _)| code == "data_pointers_incomplete")
}

#[test]
fn a_table_of_packed_pointers_refers_to_its_functions_and_texts() {
    let text = analyze(macho64()).strings.iter().find(|s| s.text == HELLO).unwrap().addr;
    let slot = |i: u64| MACHO_BASE + TABLE as u64 + i * 8;
    // `next` counts 4 or 8 bytes. The word after the first pointer is a number that would unpack to the
    // function, and the last one is an import whose number is the function's distance from the base.
    for (format, unit, import, signed, base) in
        [(2u16, 4, TOP, 0, MACHO_BASE), (6, 4, TOP, 0, 0), (1, 8, BIT_62, 0, MACHO_BASE), (9, 8, BIT_62, TOP, 0), (12, 8, BIT_62, TOP | (0x1234 << 32), 0)]
    {
        let next = |words: u64| (words * 8 / unit) << 51;
        let function = if signed == 0 { base } else { 0 } + HELPER;
        let words = [signed | next(2) | function, HELPER, next(1) | (base + text - MACHO_BASE), import | HELPER];
        let data = chained(format, &words);
        for data in [macho_fat(std::slice::from_ref(&data)), data] {
            let program = analyze(data);
            assert_eq!(from_data(&program, MACHO_BASE + HELPER, XrefKind::Pointer), [slot(0)], "format {format}");
            assert_eq!(from_data(&program, text, XrefKind::String), [slot(2)], "format {format}");
            assert!(!incomplete(&program));
        }
    }
}

#[test]
fn pointers_that_cannot_be_followed_are_said() {
    let word = HELPER;
    assert!(!incomplete(&analyze(chained(6, &[word]))));
    // A chain that leaves its page, and a kernel's format.
    let runs_out = analyze(chained(6, &[word | (0xfff << 51)]));
    assert!(incomplete(&runs_out));
    assert_eq!(from_data(&runs_out, MACHO_BASE + HELPER, XrefKind::Pointer).len(), 1);
    assert!(incomplete(&analyze(chained(8, &[word]))));
    // Where the description says something else: another version, no starts at all, two segments or
    // three instead of four, a segment's part outside of it, pages of a size there is none of, another
    // segment's address, one page more than its size has room for, several chains in a page (32-bit
    // images only).
    let another =
        [(0, 1), (4, 0), (28, 2), (28, 3), (40, 0x7fff_0000), (52, 0x400 | (6 << 16)), (56, 0x2000), (68, 2 | (0x200 << 16)), (68, 1 | (0x8001 << 16))];
    for (at, value) in another {
        let mut data = chained(6, &[word]);
        put(&mut data, PAYLOAD + at, &u32::to_le_bytes(value));
        assert!(incomplete(&analyze(data)), "{at}: {value:#x}");
    }
    // The starts inside the header, whose fields then read as four segments without pointers.
    let mut data = chained(6, &[word]);
    put(&mut data, PAYLOAD + 4, &[8u32, 4, 0, 0, 0, 0].map(u32::to_le_bytes).concat());
    assert!(incomplete(&analyze(data)));
    // A pointer that runs over the end of its page, into a second one.
    let mut data = chained(6, &[word]);
    data.resize(0x3000, 0);
    let name = data.windows(7).position(|name| name == b"__DATA\0").unwrap();
    for size in [24, 40] {
        put(&mut data, name + size, &0x2000u64.to_le_bytes());
    }
    put(&mut data, PAYLOAD + 68, &(1u32 | (0xffc << 16)).to_le_bytes());
    assert!(incomplete(&analyze(data)));
    // No segment has pointers: nothing is missing.
    let mut none = chained(6, &[word]);
    put(&mut none, PAYLOAD + 40, &[0; 4]);
    assert!(!incomplete(&analyze(none)));
}

/// A program that is always loaded at its own address has plain addresses that no chain lists. In one
/// that is moved the same word can only be a number.
#[test]
fn a_program_that_is_not_moved_keeps_its_plain_addresses() {
    // The class's method list in `macho64()`, a section no chain here reaches.
    let (word, function) = (MACHO_BASE + 0x10a0, MACHO_BASE + MACHO_TEXT_OFF + x64::HIDDEN);
    for (moved, from) in [(false, vec![word]), (true, vec![])] {
        let mut data = chained(6, &[TOP | 1]);
        // MH_PIE
        data[26] = if moved { data[26] | 0x20 } else { data[26] & !0x20 };
        assert_eq!(from_data(&analyze(data), function, XrefKind::Pointer), from, "moved: {moved}");
    }
}

#[test]
fn a_chain_is_read_from_the_segment_it_belongs_to() {
    let mut data = chained(6, &[HELPER]);
    // The first segment gets the address of __DATA, but maps the start of the file.
    for (field, value) in [(24, MACHO_BASE + 0x1000), (32, 0x1000), (40, 0), (48, 0x1000)] {
        put(&mut data, 32 + field, &value.to_le_bytes());
    }
    let program = analyze(data);
    assert_eq!(from_data(&program, MACHO_BASE + HELPER, XrefKind::Pointer), [MACHO_BASE + TABLE as u64]);
}

#[test]
fn damaged_chains_never_panic() {
    let data = chained(6, &[HELPER | (2 << 51), HELPER]);
    let mut damaged = mutations(&data);
    for at in PAYLOAD..PAYLOAD + 0x50 {
        let mut one = data.clone();
        one[at] = 0xff;
        damaged.push(one);
    }
    for data in damaged {
        if let Ok(image) = Image::parse(Arc::from(data)) {
            let _ = Program::analyze(&image, &Limits::default(), &NoControl);
        }
    }
}
