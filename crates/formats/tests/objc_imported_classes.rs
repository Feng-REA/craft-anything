//! An Objective-C class or category that builds on another library's class names that class by its
//! import: the packed pointer holds a number in the image's import table, not an address.

use craft_anything_formats::{binary::parse_binary, macho};
use craft_anything_testkit::{MACHO_BASE, OBJC_CLASS, macho64, mutations};

const CLASS: usize = 0x1018;
const CATEGORY: usize = 0x1200;
const PAYLOAD: usize = 0x1800;
/// `DYLD_CHAINED_PTR_*`
const PTR_ARM64E: u16 = 1;
const PTR_64: u16 = 2;
const PTR_64_OFFSET: u16 = 6;
const PTR_ARM64E_USERLAND: u16 = 9;
const PTR_ARM64E_USERLAND24: u16 = 12;
const TOP: u64 = 1 << 63;
const BIT_62: u64 = 1 << 62;

fn put(data: &mut [u8], offset: usize, bytes: &[u8]) {
    data[offset..offset + bytes.len()].copy_from_slice(bytes);
}

fn load_command(data: &mut [u8], cmd: u32, size: u32) -> usize {
    let word = |o: usize| u32::from_le_bytes(data[o..o + 4].try_into().unwrap());
    let (count, bytes) = (word(16), word(20));
    let at = 32 + bytes as usize;
    put(data, 16, &(count + 1).to_le_bytes());
    put(data, 20, &(bytes + size).to_le_bytes());
    put(data, at, &cmd.to_le_bytes());
    put(data, at + 4, &size.to_le_bytes());
    at
}

/// `macho64()` with packed pointers of this format and three imports, the last of which ends its description.
fn chained(pointer_format: u16, imports_format: u32) -> Vec<u8> {
    let mut data = macho64();
    let names = ["_puts", "_OBJC_CLASS_$_NSObject", "_OBJC_CLASS_$_NSException"];
    let mut symbols = vec![0u8];
    let mut imports = Vec::new();
    for name in names {
        let at = symbols.len() as u32;
        symbols.extend_from_slice(name.as_bytes());
        symbols.push(0);
        match imports_format {
            3 => imports.extend_from_slice(&[[1, at].map(u32::to_le_bytes).concat(), vec![0; 8]].concat()),
            2 => imports.extend_from_slice(&[1 | (at << 9), 0].map(u32::to_le_bytes).concat()),
            _ => imports.extend_from_slice(&(1 | (at << 9)).to_le_bytes()),
        }
    }
    // Header, then the starts: four segments, of which only the third (__DATA) has pointers.
    let (starts, segment) = (28u32, 20u32);
    let imports_at = starts + segment + 24;
    let mut payload: Vec<u8> = [0, starts, imports_at, imports_at + imports.len() as u32, names.len() as u32, imports_format, 0, 4, 0, 0, segment, 0, 24]
        .iter()
        .flat_map(|word: &u32| word.to_le_bytes())
        .collect();
    payload.extend_from_slice(&0x1000u16.to_le_bytes());
    payload.extend_from_slice(&pointer_format.to_le_bytes());
    payload.resize(imports_at as usize, 0);
    payload.extend_from_slice(&imports);
    payload.extend_from_slice(&symbols);
    put(&mut data, PAYLOAD, &payload);
    let at = load_command(&mut data, 0x8000_0034, 16);
    put(&mut data, at + 8, &(PAYLOAD as u32).to_le_bytes());
    put(&mut data, at + 12, &(payload.len() as u32).to_le_bytes());
    data
}

fn objc(data: &[u8]) -> macho::ObjcMetadata {
    macho::objc_metadata(data, &parse_binary(data).unwrap())
}

#[test]
fn a_superclass_in_another_library_is_named_by_its_import() {
    let own = MACHO_BASE + CLASS as u64;
    for (format, word, superclass) in [
        (PTR_64, TOP | 1, Some("NSObject")),
        (PTR_64_OFFSET, TOP | (1 << 51) | 2, Some("NSException")),
        (PTR_ARM64E_USERLAND, BIT_62 | 1, Some("NSObject")),
        (PTR_ARM64E_USERLAND24, TOP | BIT_62 | (0xabcd << 32) | 2, Some("NSException")),
        // An import that isn't a class, and one that isn't in the table.
        (PTR_64, TOP, None),
        (PTR_64, TOP | 3, None),
        // The top bit alone marks a signed pointer into this image in one format, an import in the other.
        (PTR_ARM64E_USERLAND, TOP | CLASS as u64, Some(OBJC_CLASS)),
        (PTR_64_OFFSET, TOP | CLASS as u64, None),
        (PTR_64, own, Some(OBJC_CLASS)),
        (PTR_64, 0, None),
    ] {
        let mut data = chained(format, 1);
        put(&mut data, CLASS + 8, &word.to_le_bytes());
        for data in [craft_anything_testkit::macho_fat(&[data.clone()]), data] {
            let found = objc(&data);
            assert_eq!(found.classes.len(), 1);
            assert_eq!(found.classes[0].superclass.as_deref(), superclass, "format {format}, {word:#x}");
            // An import without a class's name is said; a root class needs no word.
            assert_eq!(found.warnings.is_empty(), superclass.is_some() || word == 0, "{:?}", found.warnings);
        }
    }
    // What another library holds at the place of a class's own data isn't this file's data at 0x1040.
    let mut data = chained(PTR_64_OFFSET, 1);
    put(&mut data, CLASS + 32, &(TOP | 0x1040).to_le_bytes());
    assert!(objc(&data).classes.is_empty());
}

/// arm64e pointers into the image itself are 43 bits wide, or 32 bits from the base when signed.
#[test]
fn a_class_far_from_the_base_is_found_in_the_arm64e_formats() {
    const FAR: u64 = 0x11_0000_0000;
    for (format, word) in [(PTR_ARM64E, FAR + 0x18), (PTR_ARM64E_USERLAND, FAR + 0x18 - MACHO_BASE)] {
        let mut data = chained(format, 1);
        // The sectionless first segment maps the data a second time, far away.
        for (field, value) in [(24, FAR), (32, 0x1000), (40, 0x1000), (48, 0x1000)] {
            put(&mut data, 32 + field, &value.to_le_bytes());
        }
        put(&mut data, CLASS + 8, &((1 << 51) | word).to_le_bytes());
        assert_eq!(objc(&data).classes[0].superclass.as_deref(), Some(OBJC_CLASS), "format {format}");
    }
}

#[test]
fn a_name_that_does_not_end_in_the_table_is_said() {
    let mut data = chained(PTR_64, 1);
    put(&mut data, CLASS + 8, &(TOP | 2).to_le_bytes());
    assert_eq!(objc(&data).classes[0].superclass.as_deref(), Some("NSException"));
    let size = data.windows(4).position(|w| w == 0x8000_0034u32.to_le_bytes()).unwrap() + 12;
    data[size] -= 3;
    let found = objc(&data);
    assert_eq!((found.classes[0].superclass.as_deref(), found.warnings.len()), (None, 1));
}

/// The system refuses such an image too. Nothing then says what marks an import.
#[test]
fn segments_that_name_different_formats_are_said() {
    let mut data = chained(PTR_64, 1);
    put(&mut data, CLASS + 8, &(TOP | CLASS as u64).to_le_bytes());
    // The last segment gets a description too: that of __DATA, but in another format.
    let (starts, info) = (PAYLOAD + 28, PAYLOAD + 48);
    let spare = 0x400;
    let copy = data[info..info + 24].to_vec();
    put(&mut data, PAYLOAD + spare, &copy);
    put(&mut data, PAYLOAD + spare + 6, &PTR_ARM64E_USERLAND.to_le_bytes());
    put(&mut data, starts + 16, &(spare as u32 - 28).to_le_bytes());
    let size = data.windows(4).position(|w| w == 0x8000_0034u32.to_le_bytes()).unwrap() + 12;
    put(&mut data, size, &0x500u32.to_le_bytes());
    let found = objc(&data);
    assert_eq!((found.classes[0].superclass.as_deref(), found.warnings.len()), (Some(OBJC_CLASS), 1));
    // The format of kernel collections isn't read here, and a payload of zeros has none.
    let mut zeros = chained(PTR_64, 1);
    put(&mut zeros, PAYLOAD, &[0; 28]);
    for data in [chained(8, 1), zeros] {
        assert_eq!(objc(&data).warnings.len(), 1);
    }
}

#[test]
fn categories_on_two_classes_of_another_library_name_both() {
    for imports_format in 1..=3 {
        let mut data = chained(PTR_64_OFFSET, imports_format);
        let name = data[0x10b0..0x10b8].to_vec();
        for (category, import) in [(CATEGORY, 1u64), (CATEGORY + 0x40, 2)] {
            put(&mut data, category, &name);
            put(&mut data, category + 8, &(TOP | import).to_le_bytes());
        }
        // The class list becomes a category list.
        let header = data.windows(16).position(|w| w == b"__objc_classlist").unwrap();
        put(&mut data, header, b"__objc_catlist\0\0");
        put(&mut data, header + 32, &(MACHO_BASE + 0x1300).to_le_bytes());
        put(&mut data, header + 40, &16u64.to_le_bytes());
        put(&mut data, header + 48, &0x1300u32.to_le_bytes());
        put(&mut data, 0x1300, &(MACHO_BASE + CATEGORY as u64).to_le_bytes());
        put(&mut data, 0x1308, &(MACHO_BASE + CATEGORY as u64 + 0x40).to_le_bytes());
        let found = objc(&data);
        let classes: Vec<_> = found.classes.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(classes, ["NSObject", "NSException"], "imports format {imports_format}");
        assert!(found.warnings.is_empty());
    }
}

/// Before packed pointers the word is zero and the name is in the load command's opcodes.
#[test]
fn an_older_image_says_that_a_superclass_is_not_named() {
    let mut data = macho64();
    load_command(&mut data, 0x8000_0022, 48);
    let found = objc(&data);
    assert_eq!((found.classes[0].superclass.as_deref(), found.warnings.len()), (None, 1));
    // The class says itself that it is a root class: nothing is missing.
    put(&mut data, 0x1040, &2u32.to_le_bytes());
    assert!(objc(&data).warnings.is_empty());
}

#[test]
fn damaged_import_tables_never_panic() {
    let mut data = chained(PTR_64_OFFSET, 1);
    put(&mut data, CLASS + 8, &(TOP | 1).to_le_bytes());
    for damaged in mutations(&data) {
        if let Ok(binary) = parse_binary(&damaged) {
            let _ = macho::objc_metadata(&damaged, &binary);
        }
    }
    for at in PAYLOAD..PAYLOAD + 0x60 {
        for value in [0xffu8, 0x80, 1] {
            let mut damaged = data.clone();
            damaged[at] = value;
            let _ = objc(&damaged);
        }
    }
}
