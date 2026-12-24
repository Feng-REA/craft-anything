//! Object files (`.o`, `.obj`): sections that all start at address 0, and calls that lead nowhere
//! until the relocations are followed. Layouts: the ELF gABI with its x86-64 and AArch64
//! supplements, the PE/COFF specification, and Apple's `<mach-o/loader.h>` and `<mach-o/reloc.h>`.

use craft_anything_disasm::dataflow::def_use;
use craft_anything_disasm::pseudo::lift;
use craft_anything_disasm::{Image, Limits, NoControl, Program, XrefKind};
use craft_anything_testkit::mutations;
use craft_anything_testkit::object_file::{self, Relocation};
use std::sync::Arc;

/// Where `alpha` is in its section, behind `zero` and its padding.
const ALPHA: u32 = 0x200;
/// Name, section, and where in it. `ext` is in another file.
const SYMBOLS: [(&str, Option<usize>, u32); 4] = [("zero", Some(0), 0), ("alpha", Some(0), ALPHA), ("beta", Some(1), 0), ("ext", None, 0)];
const EXT: usize = 3;

/// A call without its target: the section, where in it, and whether it's for `ext` or `alpha`.
type Call = (usize, u32, bool);

/// The code of two sections: `zero` and `alpha`, then `beta`. `alpha` calls `ext`, `beta` calls
/// `ext` and `alpha`.
fn sample(arm64: bool) -> ([Vec<u8>; 2], [Call; 3]) {
    let (mut near, alpha, beta, at) = if arm64 {
        // stp x29, x30, [sp, #-16]!; bl …; ldp x29, x30, [sp], #16; ret
        let (enter, call, leave, ret) = (0xa9bf_7bfd, 0x9400_0000, 0xa8c1_7bfd, 0xd65f_03c0);
        (u32s(&[ret]), u32s(&[enter, call, leave, ret]), u32s(&[enter, call, call, leave, ret]), [4, 4, 8])
    } else {
        // sub rsp, 8; call …; add rsp, 8; ret. The number in `beta`'s `mov edi, …` is no address,
        // though there is code at that address.
        let (enter, call, leave) = ([0x48, 0x83, 0xec, 8], [0xe8, 0, 0, 0, 0], [0x48, 0x83, 0xc4, 8, 0xc3]);
        let number = [vec![0xbf], u32s(&[ALPHA + 4])].concat();
        (vec![0xc3], [&enter[..], &call, &leave].concat(), [&enter[..], &number, &call, &call, &leave].concat(), [5, 10, 15])
    };
    near.resize(ALPHA as usize, 0);
    near.extend(alpha);
    ([near, beta], [(0, ALPHA + at[0], true), (1, at[1], true), (1, at[2], false)])
}

/// Name and size of each function of the sample.
fn whole(arm64: bool) -> [(&'static str, u64); 3] {
    if arm64 { [("zero", 4), ("alpha", 16), ("beta", 20)] } else { [("zero", 1), ("alpha", 14), ("beta", 24)] }
}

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

fn elf(arm64: bool) -> Vec<u8> {
    let ([near, beta], calls) = sample(arm64);
    let (machine, kind, behind) = if arm64 { (183, 283, 0) } else { (62, 4, 4) };
    // `alpha` is given as a place in its section.
    let relocations = calls.map(|(section, at, ext)| {
        let (symbol, offset) = if ext { (EXT + 2, 0) } else { (0, i64::from(ALPHA)) };
        Relocation { section, at, kind, symbol, addend: offset - behind }
    });
    object_file::elf(machine, &[(".text", 6, &near), (".text", 6, &beta)], &SYMBOLS, &relocations)
}

/// The x86-64 sample with other code for `beta`, its relocations, and data.
fn with_beta(beta: &[u8], data: &[u8], relocations: &[Relocation]) -> Vec<u8> {
    let near = sample(false).0[0].clone();
    let alphas_own = Relocation { section: 0, at: ALPHA + 5, kind: 4, symbol: EXT + 3, addend: -4 };
    object_file::elf(62, &[(".text", 6, &near), (".text", 6, beta), (".data", 3, data)], &SYMBOLS, &[&[alphas_own], relocations].concat())
}

fn coff(arm64: bool) -> Vec<u8> {
    let (mut code, calls) = sample(arm64);
    let mut out = vec![0; 20 + 2 * 40];
    for (i, bytes) in code.iter_mut().enumerate() {
        let mut table = Vec::new();
        let calls: Vec<_> = calls.iter().filter(|c| c.0 == i).collect();
        for &&(_, at, ext) in &calls {
            table.extend(u32s(&[at, if ext { EXT as u32 + 2 } else { 0 }]));
            table.extend(if arm64 { [3, 0] } else { [4, 0] });
            if !ext {
                // `alpha` is given as a place in its section, which the code itself holds.
                let held = if arm64 { 0x9400_0000 | ALPHA >> 2 } else { ALPHA };
                bytes[at as usize..at as usize + 4].copy_from_slice(&u32s(&[held]));
            }
        }
        let (at, relocations) = (put(&mut out, bytes), put(&mut out, &table));
        let header = [b".text\0\0\0".to_vec(), u32s(&[0, 0, bytes.len() as u32, at, relocations, 0, calls.len() as u32, 0x6050_0020])].concat();
        out[20 + i * 40..60 + i * 40].copy_from_slice(&header);
    }
    let mut symbols = Vec::new();
    let sections = (0..2).map(|i| (".text", Some(i), 0, 0, 3));
    for (name, section, value, kind, class) in sections.chain(SYMBOLS.map(|(n, section, value)| (n, section, value, 0x20, 2))) {
        symbols.extend(format!("{name:\0<8}").bytes());
        symbols.extend(u32s(&[value, section.map_or(0, |s| s as u32 + 1) | kind << 16]));
        symbols.extend([class, 0]);
    }
    symbols.extend(u32s(&[4]));
    let at = put(&mut out, &symbols);
    out[..16].copy_from_slice(&u32s(&[2 << 16 | if arm64 { 0xaa64 } else { 0x8664 }, 0, at, 6]));
    out
}

fn macho(arm64: bool) -> Vec<u8> {
    let (code, calls) = sample(arm64);
    let commands = 72 + 2 * 80 + 24;
    let mut out = vec![0; 32 + commands];
    let at = [put(&mut out, &code[0]), put(&mut out, &code[1])];
    let base = at[0];
    let mut sections = Vec::new();
    for (i, bytes) in code.iter().enumerate() {
        let mut table = Vec::new();
        for &(_, at, ext) in calls.iter().filter(|c| c.0 == i) {
            // Here the symbol is always the function's own.
            let symbol = if ext { EXT as u32 } else { 1 };
            table.extend(u32s(&[at, symbol | 1 << 24 | 2 << 25 | 1 << 27 | 2 << 28]));
        }
        sections.extend(format!("{:\0<16}{:\0<16}", "__text", "__TEXT").bytes());
        sections.extend(u64s(&[u64::from(at[i] - base), bytes.len() as u64]));
        sections.extend(u32s(&[at[i], 3, put(&mut out, &table), table.len() as u32 / 8, 0x8000_0400, 0, 0, 0]));
    }
    let (mut symbols, mut names) = (Vec::new(), vec![0u8]);
    for (name, section, value) in SYMBOLS {
        symbols.extend(u32s(&[names.len() as u32, section.map_or(1, |s| 0xf | (s as u32 + 1) << 8)]));
        symbols.extend(u64s(&[u64::from(section.map_or(0, |s| at[s] - base) + value)]));
        names.extend(name.bytes().chain([0]));
    }
    let (symbols_at, names_at) = (put(&mut out, &symbols), put(&mut out, &names));
    let size = u64::from(names_at - base);
    let (cpu, subtype) = if arm64 { (0x0100_000c, 0) } else { (0x0100_0007, 3) };
    let header = [
        u32s(&[0xfeed_facf, cpu, subtype, 1, 2, commands as u32, 0, 0, 0x19, 72 + 2 * 80, 0, 0, 0, 0]),
        u64s(&[0, size, base.into(), size]),
        u32s(&[7, 7, 2, 0]),
        sections,
        u32s(&[2, 24, symbols_at, 4, names_at, names.len() as u32]),
    ]
    .concat();
    out[..header.len()].copy_from_slice(&header);
    out
}

fn samples() -> [(&'static str, bool, Vec<u8>); 6] {
    [
        ("ELF x86-64", false, elf(false)),
        ("ELF arm64", true, elf(true)),
        ("COFF x86-64", false, coff(false)),
        ("COFF arm64", true, coff(true)),
        ("Mach-O x86-64", false, macho(false)),
        ("Mach-O arm64", true, macho(true)),
    ]
}

fn analyze(bytes: Vec<u8>) -> (Image, Program) {
    let img = Image::parse(Arc::from(bytes)).unwrap();
    let p = Program::analyze(&img, &Limits::default(), &NoControl).unwrap();
    (img, p)
}

fn functions(p: &Program) -> Vec<(&str, u64)> {
    p.functions.values().map(|f| (f.name.as_str(), f.size())).collect()
}

#[test]
fn an_object_file_has_its_functions_whole_and_they_call_what_the_relocations_say() {
    for (name, arm64, bytes) in samples() {
        let (img, p) = analyze(bytes);
        assert_eq!((functions(&p), img.bin.bits), (whole(arm64).to_vec(), 64), "{name}");
        let (alpha, beta) = (p.function_by_name("alpha").unwrap(), p.function_by_name("beta").unwrap());
        let callees: Vec<_> = p.callees(beta).into_iter().map(|c| (c.name.unwrap_or_default(), c.import, c.target == Some(alpha.entry))).collect();
        assert_eq!(callees, [("ext".to_string(), true, false), ("alpha".to_string(), false, true)], "{name}");
        if img.bin.addresses_are_ours() {
            assert_eq!(img.bin.imports.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["ext"], "{name}");
        }
        // The instruction's text says so too, and the bytes at an address are those of its function.
        let target = format!("{:#x}", alpha.entry);
        assert!(p.instructions(&img, beta, true).iter().any(|i| i.operands.contains(&target)), "{name}");
        assert_eq!(img.read(beta.entry, 4).unwrap(), &sample(arm64).0[1][..4], "{name}");
    }
}

/// Name of each callee of `beta`, and whether it's an import or called through a register.
fn callees(p: &Program) -> Vec<(Option<String>, bool, bool)> {
    p.callees(p.function_by_name("beta").unwrap()).into_iter().map(|c| (c.name, c.import, c.indirect)).collect()
}

fn says_what_is_missing(p: &Program) -> bool {
    p.limitations.iter().any(|(code, _)| code == "relocations_not_followed")
}

#[test]
fn an_address_we_cannot_tell_is_left_out() {
    let [near, beta] = sample(false).0;
    let to = |section, at, kind, symbol, addend| Relocation { section, at, kind, symbol, addend };
    let (ext, alpha) = (to(1, 10, 4, EXT + 3, -4), to(1, 15, 4, 0, i64::from(ALPHA) - 4));
    let ext_callee = (Some("ext".to_string()), true, false);
    // R_X86_64_COPY means nothing in an object file, two relocations for one field make a sum, fields
    // don't overlap or go on in the next instruction, and what is behind the start of `ext` has no name.
    let cases: [(&str, &[Relocation]); 5] = [
        ("unknown", &[Relocation { kind: 5, ..alpha }]),
        ("sum", &[alpha, alpha]),
        ("overlap", &[alpha, Relocation { at: 17, ..alpha }]),
        ("too far", &[Relocation { at: 18, ..alpha }]),
        ("behind", &[Relocation { symbol: EXT + 3, addend: 12, ..alpha }]),
    ];
    for (name, relocations) in cases {
        let (img, p) = analyze(with_beta(&beta, &[], &[&[ext], relocations].concat()));
        // That one writes over the next instruction too.
        assert!(functions(&p) == whole(false) || name == "too far", "{name}: {:?}", functions(&p));
        assert_eq!(callees(&p), [ext_callee.clone(), (None, false, false)], "{name}");
        let f = p.function_by_name("beta").unwrap();
        let call = p.instructions(&img, f, true).into_iter().find(|i| i.addr == f.entry + 14).unwrap();
        assert_eq!(call.text(), "call unresolved", "{name}");
        let code = lift(&img, &p, f, &|_| None).text;
        assert!(code.contains("unresolved(") && !code.contains("sub_"), "{name}: {code}");
        assert!(says_what_is_missing(&p), "{name}");
    }
    // One that is for a place outside its section doesn't get in the way of the other section's.
    let start = analyze(with_beta(&beta, &[], &[])).1.function_by_name("beta").unwrap().entry as u32;
    assert!(start as usize > near.len());
    let (_, p) = analyze(with_beta(&beta, &[], &[ext, alpha, Relocation { section: 0, at: start + 15, ..ext }]));
    assert_eq!(callees(&p), [ext_callee.clone(), (Some("alpha".to_string()), false, false)]);

    // Only a relocation leads to another section, not a distance that happens to: call alpha; jmp alpha.
    for branch in [0xe8, 0xe9] {
        let mut code = beta.clone();
        code[14] = branch;
        code[15..19].copy_from_slice(&ALPHA.wrapping_sub(start + 19).to_le_bytes());
        let (img, p) = analyze(with_beta(&code, &[], &[ext]));
        assert_eq!(callees(&p), [ext_callee.clone(), (None, false, false)], "{branch:x}");
        let beta = p.function_by_name("beta").unwrap();
        assert!(p.instructions(&img, beta, true).iter().any(|i| i.addr == beta.entry + 14 && i.text().ends_with(" unresolved")));
        assert!(says_what_is_missing(&p), "{branch:x}");
    }

    // Such a jump is no switch, though a table with places in the code is read before it:
    // lea rdx, [table]; movsxd rax, [rdx + rcx * 4]; jmp.
    let code = [&[0x48, 0x8d, 0x15, 0, 0, 0, 0, 0x48, 0x63, 4, 0x8a], &[0xe9, 0, 0, 0, 0][..]].concat();
    let entry = |at| to(2, at, 2, 1, i64::from(at) + 7);
    let (_, p) = analyze(with_beta(&code, &[0; 8], &[to(1, 3, 2, 2, -4), entry(0), entry(4)]));
    assert_eq!(callees(&p), [(None, false, false)]);
    assert!(p.function_by_name("beta").unwrap().jump_tables.is_empty());

    // A place behind the start of `ext` that is added to a register, with a number where the address goes:
    // mov eax, [rdi + rsi * 4 + 16]; shl dword ptr [rdi + 16], 1; add dword ptr [rdi + 16], 5; ldr w0, [x8, 16].
    // Then one that is stored: mov dword ptr [rdi + 5], 16
    let x64 = |code: &[u8], at, shown| (62, [code, &[0xc3]].concat(), at, 11, shown);
    let cases = [
        x64(&[0x8b, 0x84, 0xb7, 16, 0, 0, 0], 3, "mov eax, [rdi+rsi*4 + unresolved]"),
        x64(&[0xd1, 0xa7, 16, 0, 0, 0], 2, "shl dword ptr [rdi + unresolved], 1"),
        x64(&[0x83, 0x87, 16, 0, 0, 0, 5], 2, "add dword ptr [rdi + unresolved], 5"),
        (183, u32s(&[0xb940_1100, 0xd65f_03c0]), 0, 285, "ldr w0, [x8 + unresolved]"),
        x64(&[0xc7, 0x47, 5, 16, 0, 0, 0], 3, "mov dword ptr [rdi+5], unresolved"),
    ];
    for (machine, code, at, kind, shown) in cases {
        let symbols = [("beta", Some(0), 0), ("ext", None, 0)];
        let (img, p) = analyze(object_file::elf(machine, &[(".text", 6, &code)], &symbols, &[to(0, at, kind, 2, 16)]));
        let beta = p.function_by_name("beta").unwrap();
        let (text, code) = (p.instructions(&img, beta, true)[0].text(), lift(&img, &p, beta, &|_| None).text);
        let expected = if shown.ends_with("unresolved") { "= unresolved" } else { " + unresolved" };
        assert!(text == shown && code.contains(expected), "{text}: {code}");
    }

    // One address of 8 bytes over both numbers of an instruction is for neither: mov dword ptr [4], 5; ret
    let code = [0xc7, 4, 0x25, 4, 0, 0, 0, 5, 0, 0, 0, 0xc3];
    let (img, p) = analyze(object_file::elf(62, &[(".text", 6, &code)], &[("beta", Some(0), 0)], &[to(0, 3, 1, 1, 4)]));
    let store = &p.instructions(&img, p.function_by_name("beta").unwrap(), true)[0];
    assert_eq!((store.text().as_str(), store.refs.len()), ("mov dword ptr [unresolved], unresolved", 0));
    assert!(says_what_is_missing(&p));
}

#[test]
fn a_jump_to_another_file_is_a_call() {
    let jump = |at, kind, addend| Relocation { section: 1, at, kind, symbol: EXT + 2, addend };
    let near = sample(true).0[0].clone();
    let arm64 = object_file::elf(183, &[(".text", 6, &near), (".text", 6, &u32s(&[0x1400_0000]))], &SYMBOLS, &[jump(0, 282, 0)]);
    let x64 = |code: &[u8], at| object_file::elf(62, &[(".text", 6, &[0xc3; 0x210]), (".text", 6, code)], &SYMBOLS, &[jump(at, 4, -4)]);
    // jmp ext; je ext, then ret
    for (name, bytes) in [("arm64", arm64), ("jmp", x64(&[0xe9, 0, 0, 0, 0], 1)), ("je", x64(&[0x0f, 0x84, 0, 0, 0, 0, 0xc3], 2))] {
        let (img, p) = analyze(bytes);
        assert_eq!(callees(&p), [(Some("ext".to_string()), true, false)], "{name}");
        let code = lift(&img, &p, p.function_by_name("beta").unwrap(), &|_| None).text;
        // Pseudo-C shows no call where a conditional jump leaves the function, linked or not.
        assert!(code.contains("ext(") || name == "je", "{name}: {code}");
    }
    // What a function of the C library takes is passed on.
    let symbols = [("beta", Some(0), 0), ("puts", None, 0)];
    let (img, p) = analyze(object_file::elf(62, &[(".text", 6, &[0xe9, 0, 0, 0, 0])], &symbols, &[Relocation { section: 0, symbol: 2, ..jump(1, 4, -4) }]));
    let code = lift(&img, &p, p.function_by_name("beta").unwrap(), &|_| None).text;
    assert!(code.contains("return puts(rdi);"), "{code}");
}

#[test]
fn a_call_in_an_object_file_for_windows_takes_its_arguments_as_there() {
    // The other file's function may be one of the C library. `beta` stores an argument for it where it
    // had a number: mov [rsp + 32], ebx; nop
    for callee in ["ext", "free"] {
        let mut bytes = coff(false);
        let name = format!("{callee:\0<4}").into_bytes();
        for (old, new) in [(&b"ext\0"[..], &name[..]), (&[0xbf, 4, 2, 0, 0], &[0x89, 0x5c, 0x24, 32, 0x90])] {
            // The last one: the names of the sections end in `ext`, too.
            let at = bytes.windows(old.len()).rposition(|w| w == old).unwrap();
            bytes[at..at + old.len()].copy_from_slice(new);
        }
        let (img, p) = analyze(bytes);
        for name in ["alpha", "beta"] {
            let f = p.function_by_name(name).unwrap();
            let code = lift(&img, &p, f, &|_| None).text;
            let (_, call) = code.split_once(&format!("{callee}(")).unwrap();
            let arguments: Vec<_> = call.split(')').next().unwrap().split(", ").filter(|a| !a.is_empty()).collect();
            // Only from the four registers of Windows, and from the stack behind the room for those.
            assert!(arguments.iter().all(|a| ["rcx", "rdx", "r8", "r9", "ebx"].contains(a)), "{name}: {code}");
            if callee == "free" {
                assert!(arguments.contains(&"rcx"), "{name}: {code}");
            } else {
                assert_eq!(arguments.contains(&"ebx"), name == "beta", "{name}: {code}");
            }
            let flow = def_use(&img, &p, f, 100, 100);
            let defines = |kind| flow.nodes.iter().filter(|n| n.kind == kind).flat_map(|n| n.defines.clone()).collect::<Vec<_>>();
            assert_eq!(defines("parameter"), ["rcx", "rdx", "r8", "r9"], "{name}");
            // A call leaves `rdi` and `rsi` as they are.
            assert!(defines("instruction").contains(&"r11".to_string()) && !defines("instruction").contains(&"rdi".to_string()), "{name}: {flow:?}");
        }
    }
}

#[test]
fn a_number_is_an_address_only_where_a_relocation_says_so() {
    let to = |section, at, kind, symbol, addend| Relocation { section, at, kind, symbol, addend };
    // cmp edi, 2; ja (the last ret); jmp [rdi * 8 + table]; ret; ret; ret
    let switch = [&[0x83, 0xff, 2, 0x77, 9, 0xff, 0x24, 0xfd][..], &[0; 4], &[0xc3; 3]].concat();
    // The switch table with an entry we can't tell, pointers to `beta` and `zero`, and the address of
    // `beta` in 4 bytes, which is no pointer here.
    let entry = |i: u32, kind| to(2, i * 8, kind, 1, 12 + i64::from(i));
    let relocations = [to(1, 8, 11, 2, 0), entry(0, 1), entry(1, 5), entry(2, 1), to(2, 24, 1, 1, 0), to(2, 32, 1, 0, 0), to(2, 40, 10, 1, 0)];
    let (img, p) = analyze(with_beta(&switch, &[0; 48], &relocations));
    let (zero, beta) = (p.function_by_name("zero").unwrap(), p.function_by_name("beta").unwrap());
    assert_eq!(beta.jump_tables.iter().map(|t| t.targets.clone()).collect::<Vec<_>>(), [[beta.entry + 12]]);
    assert!(says_what_is_missing(&p));
    let data = img.bin.sections[2].addr;
    let pointers = |to| p.xrefs_to.get(&to).into_iter().flatten().filter(|x| x.kind == XrefKind::Pointer).map(|x| x.from - data).collect::<Vec<_>>();
    assert_eq!((pointers(beta.entry), pointers(zero.entry)), (vec![24], vec![32]));

    // A table of distances, at address 0: cmp edi, 1; ja (the last ret); lea rax, [rip + table];
    // movsxd rcx, [rax + rdi * 4]; add rcx, rax; jmp rcx; ret; ret; ret
    let code = [0x83, 0xff, 1, 0x77, 18, 0x48, 0x8d, 5, 0, 0, 0, 0, 0x48, 0x63, 0x0c, 0xb8, 0x48, 1, 0xc1, 0xff, 0xe1, 0xc3, 0xc3, 0xc3];
    let relocations = [to(0, 0, 2, 1, 21), to(0, 4, 2, 1, 22 + 4), to(1, 8, 2, 0, -4)];
    let (_, p) = analyze(object_file::elf(62, &[(".rodata", 2, &[0; 8]), (".text", 6, &code)], &[("beta", Some(1), 0)], &relocations));
    let beta = p.function_by_name("beta").unwrap();
    assert_eq!(beta.jump_tables.iter().map(|t| (t.table, t.targets.clone())).collect::<Vec<_>>(), [(0, vec![beta.entry + 21, beta.entry + 22])]);

    // mov dword ptr [rip + data], (a number, the same as the address of the data); mov edi, zero; ret
    let store = |number: u32| [&[0xc7, 5, 0, 0, 0, 0][..], &number.to_le_bytes(), &[0xbf, 0, 0, 0, 0, 0xc3]].concat();
    let relocations = [to(1, 2, 2, 2, -8), to(1, 11, 10, 0, 0)];
    let refs = |img: &Image, p: &Program| p.instructions(img, p.function_by_name("beta").unwrap(), false).into_iter().map(|i| i.refs).collect::<Vec<_>>();
    let (img, p) = analyze(with_beta(&store(data as u32), &[0; 48], &relocations));
    assert_eq!(refs(&img, &p), [vec![img.bin.sections[2].addr], vec![0], vec![]]);

    // One of two numbers: mov dword ptr [0], zero; mov dword ptr [zero], 0 (which is where `zero` is); shl dword ptr [data], 1; ret
    let store = [&[0xc7, 4, 0x25][..], &[0; 8]].concat();
    let code = [&store[..], &store, &[0xd1, 0x24, 0x25, 0, 0, 0, 0, 0xc3]].concat();
    let (img, p) = analyze(with_beta(&code, &[0; 48], &[to(1, 7, 10, 0, 0), to(1, 11 + 3, 10, 0, 0), to(1, 22 + 3, 10, 2, 0)]));
    assert_eq!(refs(&img, &p), [vec![0], vec![0], vec![img.bin.sections[2].addr], vec![]]);

    // zero: mov dword ptr [0], (the distance from its end to 0); ret. beta: mov eax, [0]; call [0]; lea rax, [rip + zero]; ret.
    // Only the last counts from itself.
    let zero = [&[0xc7, 4, 0x25, 0, 0, 0, 0][..], &u32s(&[11u32.wrapping_neg()]), &[0xc3]].concat();
    let beta = [&[0x8b, 4, 0x25, 0, 0, 0, 0, 0xff, 0x14, 0x25, 0, 0, 0, 0, 0x48, 0x8d, 5][..], &u32s(&[33u32.wrapping_neg()]), &[0xc3]].concat();
    let (_, p) = analyze(object_file::elf(62, &[(".text", 6, &[zero, beta].concat())], &[("zero", Some(0), 0), ("beta", Some(0), 12)], &[]));
    let from: Vec<_> = p.xrefs_to[&0].iter().map(|x| x.from).collect();
    assert_eq!((from, callees(&p)), (vec![26], vec![(None, false, true)]));

    // mov edi, (behind 2 GiB of zeros), as a number and as one that is widened by its sign; ret
    let code = [0xbf, 0, 0, 0, 0, 0xbf, 0, 0, 0, 0, 0xc3];
    let sections: [(&str, u64, &[u8]); 3] = [(".text", 6, &code), (".bss", 3, &[]), (".data", 3, &[0; 8])];
    let far = [10, 11].map(|kind| Relocation { section: 0, at: 1 + 5 * (kind - 10), kind, symbol: 2, addend: 0 });
    let mut bytes = object_file::elf(62, &sections, &[("beta", Some(0), 0)], &far);
    let bss = u32::from_le_bytes(bytes[40..44].try_into().unwrap()) as usize + 2 * 64;
    bytes[bss + 4] = 8;
    bytes[bss + 32..bss + 40].copy_from_slice(&u64s(&[1 << 31]));
    let (img, p) = analyze(bytes);
    let data = img.bin.sections[2].addr;
    assert!(data > 1 << 31);
    let texts: Vec<_> = p.instructions(&img, p.function_by_name("beta").unwrap(), true).iter().map(|i| i.text()).collect();
    assert_eq!(texts, [format!("mov edi, {data:#x}"), "mov edi, unresolved".into(), "ret".into()]);
}

#[test]
fn a_file_with_more_relocations_than_we_read_has_no_complete_list() {
    let mut img = Image::parse(Arc::from(elf(false))).unwrap();
    for (left_out, said) in [(false, [false; 2]), (true, [true; 2])] {
        img.bin.relocations_truncated = left_out;
        let p = Program::analyze(&img, &Limits::default(), &NoControl).unwrap();
        assert_eq!([p.discovery_capped(), says_what_is_missing(&p)], said);
    }
}

/// The x86-64 sample as a Mach-O file, which keeps the addresses it was written with: `beta` is 2 bytes
/// below the top of them, and starts with mov eax, [rdi + 8]; nop.
fn macho_at_the_top() -> Vec<u8> {
    let mut bytes = macho(false);
    let code = &sample(false).0[1];
    let at = bytes.windows(code.len()).position(|w| w == code).unwrap();
    bytes[at..at + 4].copy_from_slice(&[0x8b, 0x47, 8, 0x90]);
    // Its address: in the header of the second section, and in the symbol.
    let section = 32 + 72 + 80 + 32;
    let address = bytes[section..section + 8].to_vec();
    let symbol = bytes.windows(8).rposition(|w| w == address).unwrap();
    assert!(symbol > at);
    for at in [section, symbol] {
        bytes[at..at + 8].copy_from_slice(&(u64::MAX - 1).to_le_bytes());
    }
    bytes
}

#[test]
fn damaged_object_files_never_panic() {
    let whole = macho_at_the_top();
    for bytes in samples().map(|(_, _, bytes)| bytes).iter().chain([&whole]) {
        for damaged in mutations(bytes).into_iter().chain([bytes.clone()]) {
            if let Ok(img) = Image::parse(Arc::from(damaged)) {
                let _ = Program::analyze(&img, &Limits::default(), &NoControl);
            }
        }
    }
}
