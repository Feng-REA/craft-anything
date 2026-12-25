//! ELF object files (`.o`): sections that all start at address 0, and relocations for what the linker
//! fills in. Layout: the ELF gABI with its x86-64 and AArch64 supplements.

fn u32s(v: &[u32]) -> Vec<u8> {
    v.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn u64s(v: &[u64]) -> Vec<u8> {
    v.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// Append at a multiple of 8, and say where.
fn put(out: &mut Vec<u8>, bytes: &[u8]) -> u32 {
    out.resize(out.len().next_multiple_of(8), 0);
    let at = out.len() as u32;
    out.extend_from_slice(bytes);
    at
}

/// A place the linker fills in.
#[derive(Debug, Clone, Copy)]
pub struct Relocation {
    /// The section, and where in it.
    pub section: usize,
    pub at: u32,
    pub kind: u32,
    /// The sections' own symbols come first, then the named ones.
    pub symbol: usize,
    pub addend: i64,
}

/// `machine` is 62 (x86-64) or 183 (AArch64). `sections` have a name, flags and bytes; `symbols` a name,
/// their section (none for one in another file) and where they are in it.
pub fn elf(machine: u32, sections: &[(&str, u64, &[u8])], symbols: &[(&str, Option<usize>, u32)], relocations: &[Relocation]) -> Vec<u8> {
    let mut out = vec![0; 64];
    let mut names = vec![0u8];
    let mut name = |n: &str| {
        let at = names.len() as u32;
        names.extend(n.bytes().chain([0]));
        at
    };
    let n = sections.len();
    let mut headers = vec![0u8; 64];
    let mut header = |name: u32, kind: u32, flags: u64, at: u32, size: usize, link: usize, info: usize| {
        headers.extend([u32s(&[name, kind]), u64s(&[flags, 0, at.into(), size as u64]), u32s(&[link as u32, info as u32]), u64s(&[8, 24])].concat());
    };
    for (section, flags, bytes) in sections {
        header(name(section), 1, *flags, put(&mut out, bytes), bytes.len(), 0, 0);
    }
    // The null symbol, one for each section, then the named ones.
    let mut table = vec![0u8; 24];
    let own = (0..n).map(|i| (0, 3, i as u16 + 1, 0));
    let named = symbols.iter().map(|&(s, section, value)| (name(s), if section.is_some() { 0x12 } else { 0x10 }, section.map_or(0, |i| i as u16 + 1), value));
    for (name, info, section, value) in own.chain(named.collect::<Vec<_>>()) {
        table.extend([&u32s(&[name])[..], &[info, 0], &u16::to_le_bytes(section), &u64s(&[value.into(), 0])].concat());
    }
    for section in 0..n {
        let of = relocations.iter().filter(|r| r.section == section);
        let bytes: Vec<u8> = of.flat_map(|r| u64s(&[r.at.into(), (r.symbol as u64 + 1) << 32 | u64::from(r.kind), r.addend as u64])).collect();
        header(name(".rela"), 4, 0, put(&mut out, &bytes), bytes.len(), 2 * n + 1, section + 1);
    }
    header(name(".symtab"), 2, 0, put(&mut out, &table), table.len(), 2 * n + 2, n + 1);
    let strings = name(".strtab");
    let at = put(&mut out, &names);
    header(strings, 3, 0, at, names.len(), 0, 0);
    let at = put(&mut out, &headers);
    out[..16].copy_from_slice(b"\x7fELF\x02\x01\x01\0\0\0\0\0\0\0\0\0");
    out[16..24].copy_from_slice(&u32s(&[machine << 16 | 1, 1]));
    out[40..44].copy_from_slice(&u32s(&[at]));
    out[52..64].copy_from_slice(&u32s(&[64, 64 << 16, (2 * n as u32 + 2) << 16 | (2 * n as u32 + 3)]));
    out
}

/// x86-64: `alpha` and `beta`, each in a section of its own. `beta` calls the two named here: `alpha`,
/// `beta` or `ext`, which is in another file.
pub fn two_functions(calls: [&str; 2]) -> Vec<u8> {
    let symbols = [("alpha", Some(0), 0), ("beta", Some(1), 0), ("ext", None, 0)];
    let symbol = |name| 2 + symbols.iter().position(|s| s.0 == name).unwrap();
    let call = |at, name| Relocation { section: 1, at, kind: 4, symbol: symbol(name), addend: -4 };
    let beta = [0xe8, 0, 0, 0, 0, 0xe8, 0, 0, 0, 0, 0xc3];
    elf(62, &[(".text", 6, &[0xc3]), (".text", 6, &beta)], &symbols, &[call(1, calls[0]), call(6, calls[1])])
}
