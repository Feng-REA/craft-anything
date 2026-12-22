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

/// Inline directory payload: a four-byte parent inode number followed by ext4_dir_entry_2 records.
fn inline_dir(parent: u32, entries: &[(u32, &str, u8)]) -> Vec<u8> {
    let mut out = parent.to_le_bytes().to_vec();
    for (ino, name, file_type) in entries {
        let padded = (8 + name.len() + 3) & !3;
        out.extend_from_slice(&ino.to_le_bytes());
        out.extend_from_slice(&(padded as u16).to_le_bytes());
        out.push(name.len() as u8);
        out.push(*file_type);
        out.extend_from_slice(name.as_bytes());
        while !out.len().is_multiple_of(4) {
            out.push(0);
        }
    }
    out
}

fn set_block_file(data: &mut [u8], number: usize, mode: u16, block: u32, content: &[u8]) {
    let io = inode(number);
    data[io..io + 256].fill(0);
    put16(data, io, mode);
    put32(data, io + 4, content.len() as u32);
    put32(data, io + 40, block);
    let start = block as usize * BS;
    data[start..start + content.len()].copy_from_slice(content);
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
fn inline_directories_list_entries_across_the_continuation() {
    let entries = [(13u32, "note", 1u8), (14, "second_file.txt", 1), (15, "third_file.txt", 1)];
    let dir = inline_dir(2, &entries);
    assert_eq!(dir.len(), 64);
    let mut data = base();
    write_inline_inode(&mut data, 12, 0x41ed, &dir);
    write_inline_inode(&mut data, 14, 0x81a4, b"second");
    put32(&mut data, 1028, 16);
    set_block_file(&mut data, 15, 0x81a4, 11, b"third file data");

    let result = extfs::read(&data, &Limits::default());
    assert!(result.complete, "{:?}", result.warnings);
    assert_eq!(result.entries.iter().find(|e| e.path == "sub/note").unwrap().data.as_deref(), Some(b"nested note".as_slice()));
    assert_eq!(result.entries.iter().find(|e| e.path == "sub/second_file.txt").unwrap().data.as_deref(), Some(b"second".as_slice()));
    assert_eq!(result.entries.iter().find(|e| e.path == "sub/third_file.txt").unwrap().data.as_deref(), Some(b"third file data".as_slice()));

    // The final inline directory entry may use rec_len 0xffff to mean "to the end of the inline data".
    let mut data2 = data.clone();
    let io = inode(12);
    put16(&mut data2, io + 40 + 44, 0xffff);
    let result = extfs::read(&data2, &Limits::default());
    assert!(result.complete, "{:?}", result.warnings);
    assert_eq!(result.entries.iter().find(|e| e.path == "sub/third_file.txt").unwrap().data.as_deref(), Some(b"third file data".as_slice()));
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
fn malformed_or_missing_continuations_are_reported_not_guessed() {
    let payload: Vec<_> = (0..100u8).collect();
    for corrupt in 0..4 {
        let mut data = base();
        write_inline_inode(&mut data, 11, 0x81a4, &payload);
        let io = inode(11);
        match corrupt {
            0 => data[io + 180..io + 184].copy_from_slice(b"junk"),
            1 => put32(&mut data, io + 168, 5),  // value stored in another inode
            2 => put32(&mut data, io + 172, 39), // one byte short
            _ => put16(&mut data, io + 166, 90), // value runs past the inode
        }
        let result = extfs::read(&data, &Limits::default());
        assert!(!result.complete, "case {corrupt}");
        assert!(result.entries.iter().find(|e| e.path == "hello.txt").unwrap().data.is_none(), "case {corrupt}");
        assert!(result.warnings.iter().any(|w| w.contains("inline data")), "case {corrupt}: {:?}", result.warnings);
    }
}

#[test]
fn inline_directory_with_a_short_continuation_is_not_guessed() {
    let entries = [(13u32, "note", 1u8), (14, "second_file.txt", 1), (15, "third_file.txt", 1)];
    let dir = inline_dir(2, &entries);
    let mut data = base();
    write_inline_inode(&mut data, 12, 0x41ed, &dir);
    write_inline_inode(&mut data, 14, 0x81a4, b"second");
    set_block_file(&mut data, 15, 0x81a4, 11, b"third file data");
    let io = inode(12);
    put32(&mut data, io + 172, 2); // continuation claims only two of the four bytes it needs
    let result = extfs::read(&data, &Limits::default());
    assert!(!result.complete);
    assert!(result.entries.iter().any(|e| e.path == "sub"));
    assert!(result.entries.iter().all(|e| !e.path.starts_with("sub/")));
    assert!(result.warnings.iter().any(|w| w.contains("inline directory not read")));
}
