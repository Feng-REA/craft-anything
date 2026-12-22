use craft_anything_formats::fsread::{Limits, extfs};

const BS: usize = 1024;
const TABLE: usize = 12 * BS;

fn put16(data: &mut [u8], at: usize, value: u16) {
    data[at..at + 2].copy_from_slice(&value.to_le_bytes());
}

fn put32(data: &mut [u8], at: usize, value: u32) {
    data[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn inode(number: usize) -> usize {
    TABLE + (number - 1) * 256
}

fn base() -> Vec<u8> {
    let mut data = craft_anything_testkit::firmware::ext_image(false);
    let inodes = data[5120..7168].to_vec();
    data.resize(TABLE + 16 * 256, 0);
    put32(&mut data, 1028, 16);
    put32(&mut data, 2056, 12);
    data[1112..1114].copy_from_slice(&256u16.to_le_bytes());
    put32(&mut data, 1120, 0x8000); // INLINE_DATA filesystem feature.
    for number in 0..16 {
        data[TABLE + number * 256..TABLE + number * 256 + 128].copy_from_slice(&inodes[number * 128..number * 128 + 128]);
    }
    data
}

/// Write an inline-data inode as ext4 stores it: the first 60 bytes in i_block and the rest in
/// a `system.data` attribute in the inode body (empty when the payload fits in i_block).
fn write_inline_inode(data: &mut [u8], number: usize, mode: u16, payload: &[u8]) {
    let io = inode(number);
    data[io..io + 256].fill(0);
    put16(data, io, mode);
    put32(data, io + 4, payload.len() as u32);
    put32(data, io + 32, 0x1000_0000);
    data[io + 40..io + 40 + payload.len().min(60)].copy_from_slice(&payload[..payload.len().min(60)]);
    data[io + 128..io + 130].copy_from_slice(&32u16.to_le_bytes());
    put32(data, io + 160, 0xea02_0000);
    data[io + 164] = 4;
    data[io + 165] = 7;
    data[io + 180..io + 184].copy_from_slice(b"data");
    let rest = &payload[payload.len().min(60)..];
    if !rest.is_empty() {
        let offs = 92 - rest.len(); // relative to IFIRST = inode + 164; value ends at inode + 256.
        put16(data, io + 166, offs as u16);
        put32(data, io + 172, rest.len() as u32);
        data[io + 164 + offs..io + 164 + offs + rest.len()].copy_from_slice(rest);
    }
}

/// Ext4 stores an inline directory's entries in two regions that each fill their own span: the
/// bytes after the four-byte parent inode in i_block (56 bytes), then the system.data value.
fn push_region(out: &mut Vec<u8>, entries: &[(u32, &str, u8)], region_len: usize) {
    let start = out.len();
    for (i, (ino, name, file_type)) in entries.iter().enumerate() {
        let pos = out.len() - start;
        let min_len = (8 + name.len() + 3) & !3;
        let rec_len = if i + 1 == entries.len() { region_len - pos } else { min_len };
        assert!(rec_len >= min_len, "entries do not fit the region");
        out.extend_from_slice(&ino.to_le_bytes());
        out.extend_from_slice(&(rec_len as u16).to_le_bytes());
        out.push(name.len() as u8);
        out.push(*file_type);
        out.extend_from_slice(name.as_bytes());
        out.resize(start + pos + min_len, 0);
    }
    out.resize(start + region_len, 0);
}

fn inline_dir(parent: u32, first: &[(u32, &str, u8)], second: &[(u32, &str, u8)], second_len: usize) -> Vec<u8> {
    let mut out = parent.to_le_bytes().to_vec();
    push_region(&mut out, first, 56);
    if !second.is_empty() {
        push_region(&mut out, second, second_len);
    }
    out
}

fn directory_fixture() -> Vec<u8> {
    let first = [(13, "note", 1), (14, "second_file.txt", 1), (15, "third.txt", 1)];
    let second = [(16, "fourth_file.txt", 1)];
    let dir = inline_dir(2, &first, &second, 40);
    assert_eq!(dir.len(), 100);
    let mut data = base();
    write_inline_inode(&mut data, 12, 0x41ed, &dir);
    write_inline_inode(&mut data, 14, 0x81a4, b"second");
    write_inline_inode(&mut data, 15, 0x81a4, b"third inline");
    write_inline_inode(&mut data, 16, 0x81a4, b"fourth content");
    data
}

#[test]
fn inline_files_read_continuation_from_the_system_data_attribute() {
    for length in [0usize, 1, 59, 60, 61, 100, 120] {
        let payload: Vec<_> = (0..length).map(|i| (i * 29 + 3) as u8).collect();
        let mut data = base();
        write_inline_inode(&mut data, 11, 0x81a4, &payload);
        let result = extfs::read(&data, &Limits::default());
        assert!(result.complete, "length {length}: {:?}", result.warnings);
        let entry = result.entries.iter().find(|e| e.path == "hello.txt").unwrap();
        assert_eq!(entry.size, length as u64);
        assert_eq!(entry.data.as_deref(), Some(payload.as_slice()), "length {length}");
        assert_eq!(result.entries.iter().find(|e| e.path == "sub/note").unwrap().data.as_deref(), Some(b"nested note".as_slice()));
    }
}

#[test]
fn inline_file_budget_still_applies_with_continuation() {
    let payload: Vec<_> = (0..100u8).collect();
    let mut data = base();
    write_inline_inode(&mut data, 11, 0x81a4, &payload);
    let result = extfs::read(&data, &Limits { max_file_bytes: 99, ..Limits::default() });
    assert!(!result.complete);
    assert!(result.entries.iter().find(|e| e.path == "hello.txt").unwrap().data.is_none());
    assert!(result.warnings.iter().any(|w| w.contains("size budget")));
}

#[test]
fn inline_directories_list_entries_in_both_regions() {
    let data = directory_fixture();
    let result = extfs::read(&data, &Limits::default());
    assert!(result.complete, "{:?}", result.warnings);
    assert_eq!(result.entries.iter().find(|e| e.path == "sub/note").unwrap().data.as_deref(), Some(b"nested note".as_slice()));
    assert_eq!(result.entries.iter().find(|e| e.path == "sub/second_file.txt").unwrap().data.as_deref(), Some(b"second".as_slice()));
    assert_eq!(result.entries.iter().find(|e| e.path == "sub/third.txt").unwrap().data.as_deref(), Some(b"third inline".as_slice()));
    assert_eq!(result.entries.iter().find(|e| e.path == "sub/fourth_file.txt").unwrap().data.as_deref(), Some(b"fourth content".as_slice()));

    // The final entry of a region may use rec_len 0xffff to reach the end of that region.
    let mut data2 = data.clone();
    let io = inode(12);
    put16(&mut data2, io + 216 + 4, 0xffff);
    let result = extfs::read(&data2, &Limits::default());
    assert!(result.complete, "{:?}", result.warnings);
    assert_eq!(result.entries.iter().find(|e| e.path == "sub/fourth_file.txt").unwrap().data.as_deref(), Some(b"fourth content".as_slice()));
}

#[test]
fn inline_directory_malformed_entry_lists_are_reported() {
    for rec_len in [4u16, 24] {
        let mut data = directory_fixture();
        let io = inode(12);
        put16(&mut data, io + 84, rec_len);
        let result = extfs::read(&data, &Limits::default());
        assert!(!result.complete, "rec_len {rec_len}");
        assert!(result.entries.iter().any(|e| e.path == "sub/note"));
        assert!(result.entries.iter().all(|e| e.path != "sub/third.txt" && e.path != "sub/fourth_file.txt"), "rec_len {rec_len}");
        assert!(result.warnings.iter().any(|w| w.contains("inline directory has a malformed entry list")), "rec_len {rec_len}: {:?}", result.warnings);
    }
}

#[test]
fn inline_data_symlinks_are_read_up_to_the_continuation() {
    for target in ["/etc/hostname".to_string(), "x".repeat(60), format!("/opt/targets/{}", "y".repeat(50))] {
        let mut data = base();
        let root = 7 * BS;
        put16(&mut data, root + 44 + 4, 12); // shrink the "sub" entry to its own record length
        let at = root + 56;
        put32(&mut data, at, 16);
        put16(&mut data, at + 4, (BS - 56) as u16);
        data[at + 6] = 3;
        data[at + 7] = 7; // symlink
        data[at + 8..at + 11].copy_from_slice(b"sym");
        write_inline_inode(&mut data, 16, 0xa1ff, target.as_bytes());

        let result = extfs::read(&data, &Limits::default());
        assert!(result.complete, "target length {}: {:?}", target.len(), result.warnings);
        let entry = result.entries.iter().find(|e| e.path == "sym").unwrap();
        assert_eq!(entry.symlink_target.as_deref(), Some(target.as_str()));
    }
}

#[test]
fn inline_symlink_targets_respect_the_file_budget() {
    let target = format!("/opt/targets/{}", "y".repeat(50));
    let mut data = base();
    let root = 7 * BS;
    put16(&mut data, root + 44 + 4, 12);
    let at = root + 56;
    put32(&mut data, at, 16);
    put16(&mut data, at + 4, (BS - 56) as u16);
    data[at + 6] = 3;
    data[at + 7] = 7;
    data[at + 8..at + 11].copy_from_slice(b"sym");
    write_inline_inode(&mut data, 16, 0xa1ff, target.as_bytes());

    let result = extfs::read(&data, &Limits { max_file_bytes: 15, ..Limits::default() });
    assert!(!result.complete);
    assert!(result.entries.iter().find(|e| e.path == "sym").unwrap().symlink_target.is_none());
    assert!(result.warnings.iter().any(|w| w.contains("size budget")), "{:?}", result.warnings);
}

#[test]
fn malformed_or_missing_continuations_are_reported_not_guessed() {
    let payload: Vec<_> = (0..100u8).collect();
    for corrupt in 0..5 {
        let mut data = base();
        let io = inode(11);
        if corrupt == 4 {
            put16(&mut data, io, 0x81a4);
            put32(&mut data, io + 4, 0);
            put32(&mut data, io + 32, 0x1000_0000);
            // A zero-size inline inode still needs a valid system.data attribute.
        } else {
            write_inline_inode(&mut data, 11, 0x81a4, &payload);
            match corrupt {
                0 => data[io + 180..io + 184].copy_from_slice(b"junk"),
                1 => put32(&mut data, io + 168, 5),  // value stored in another inode
                2 => put32(&mut data, io + 172, 39), // one byte short
                _ => put16(&mut data, io + 166, 90), // value overlaps the entry table
            }
        }
        let result = extfs::read(&data, &Limits::default());
        assert!(!result.complete, "case {corrupt}");
        assert!(result.entries.iter().find(|e| e.path == "hello.txt").unwrap().data.is_none(), "case {corrupt}");
        assert!(result.warnings.iter().any(|w| w.contains("inline data")), "case {corrupt}: {:?}", result.warnings);
    }
}

#[test]
fn inline_directory_with_a_short_continuation_is_not_guessed() {
    let mut data = directory_fixture();
    let io = inode(12);
    put32(&mut data, io + 172, 2); // continuation claims only two of the forty bytes it needs
    let result = extfs::read(&data, &Limits::default());
    assert!(!result.complete);
    assert!(result.entries.iter().any(|e| e.path == "sub"));
    assert!(result.entries.iter().all(|e| !e.path.starts_with("sub/")));
    assert!(result.warnings.iter().any(|w| w.contains("inline directory not read")), "{:?}", result.warnings);
}
