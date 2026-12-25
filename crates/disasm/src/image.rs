//! An executable image: the parsed container plus its bytes, with address-level reads and
//! instruction decoding.

use crate::DisasmError;
use crate::decode::{Insn, Mode, decode, undecoded};
use craft_anything_formats::{Arch, Binary, Format, SymbolKind};
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct Image {
    pub bin: Binary,
    pub data: Arc<[u8]>,
    /// Decoding mode; `None` when the architecture isn't supported by the built-in decoder.
    pub mode: Option<Mode>,
    arm_modes: ArmModes,
}

/// Per-address ARM/Thumb mode hints from ELF mapping symbols (`$a`, `$t`, `$d`) and tagged
/// executable symbols, exports, entry points, and function starts.
#[derive(Debug, Clone, Default)]
struct ArmModes {
    /// ARM mapping symbols: `Some(Mode::A32)` for `$a`, `Some(Mode::T32)` for `$t`, `None` for `$d`.
    mapping: BTreeMap<u64, Option<Mode>>,
    /// Function/export/entry/start addresses keyed by even address: `(size_or_zero, mode)`.
    symbols: BTreeMap<u64, (u64, Mode)>,
}

fn mapping_symbol_mode(name: &str) -> Option<Option<Mode>> {
    if name == "$a" || name.starts_with("$a.") {
        Some(Some(Mode::A32))
    } else if name == "$t" || name.starts_with("$t.") {
        Some(Some(Mode::T32))
    } else if name == "$d" || name.starts_with("$d.") {
        Some(None)
    } else {
        None
    }
}

fn same_section(bin: &Binary, a: u64, b: u64) -> bool {
    bin.section_at(a).map(|s| s.addr) == bin.section_at(b).map(|s| s.addr)
}

fn collect_arm_symbols(bin: &Binary) -> BTreeMap<u64, (u64, Mode)> {
    let mut symbols: BTreeMap<u64, (u64, Mode)> = BTreeMap::new();
    let mut record = |addr: u64, size: u64| {
        let clean = addr & !1;
        if addr != 0 && bin.is_exec(clean) {
            if addr & 1 == 1 {
                symbols
                    .entry(clean)
                    .and_modify(|(sz, mode)| {
                        *sz = (*sz).max(size);
                        *mode = Mode::T32;
                    })
                    .or_insert((size, Mode::T32));
            } else if addr & 3 == 0 {
                symbols.entry(clean).and_modify(|(sz, _)| *sz = (*sz).max(size)).or_insert((size, Mode::A32));
            }
        }
    };
    if let Some(e) = bin.entry {
        record(e, 0);
    }
    for s in &bin.symbols {
        if s.defined && s.kind == SymbolKind::Function {
            record(s.addr, s.size);
        }
    }
    for e in &bin.exports {
        record(e.addr, 0);
    }
    for &f in &bin.function_starts {
        record(f, 0);
    }
    symbols
}

impl ArmModes {
    fn from_binary(bin: &Binary) -> Self {
        if bin.arch != Arch::Arm {
            return Self::default();
        }
        let mut mapping: BTreeMap<u64, Option<Mode>> = BTreeMap::new();
        for s in &bin.symbols {
            if s.defined
                && let Some(mode) = mapping_symbol_mode(&s.name)
                && bin.is_exec(s.addr)
            {
                mapping
                    .entry(s.addr)
                    .and_modify(|cur| {
                        if cur.is_none() {
                            *cur = mode;
                        }
                    })
                    .or_insert(mode);
            }
        }
        Self { mapping, symbols: collect_arm_symbols(bin) }
    }

    fn mode_at(&self, bin: &Binary, va: u64) -> Option<Mode> {
        let mapped = self.mapping.range(..=va).next_back().filter(|&(a, _)| same_section(bin, *a, va)).map(|(&a, &m)| (a, m));
        let sym = self
            .symbols
            .range(..=va)
            .next_back()
            .filter(|&(a, (size, _))| same_section(bin, *a, va) && (*size == 0 || va < a.saturating_add(*size)))
            .map(|(&a, &(_, m))| (a, m));
        match (mapped, sym) {
            (Some((ma, mm)), Some((sa, _))) if ma >= sa => mm,
            (Some(_), Some((_, sm))) => Some(sm),
            (Some((_, mm)), None) => mm,
            (None, Some((_, sm))) => Some(sm),
            (None, None) => None,
        }
    }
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
                let seen = collect_arm_symbols(bin);
                let thumb = seen.values().filter(|&&(_, mode)| mode == Mode::T32).count();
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
        let arm_modes = ArmModes::from_binary(&bin);
        Image { bin, data, mode, arm_modes }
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

    /// File-backed bytes at `va` (never crossing the end of the section).
    pub fn read(&self, va: u64, len: usize) -> Option<&[u8]> {
        self.bin.read(&self.data, va, len)
    }

    pub fn is_exec(&self, va: u64) -> bool {
        self.bin.is_exec(va)
    }

    pub fn is_mapped(&self, va: u64) -> bool {
        self.bin.is_mapped(va)
    }

    /// Decoding mode for the instruction at `va`. ARM images select A32 or T32 from mapping
    /// symbols (`$a`/`$t`/`$d`) and tagged executable symbols/exports/entry/function starts,
    /// falling back to [`Self::mode`].
    pub fn mode_at(&self, va: u64) -> Option<Mode> {
        if self.bin.arch == Arch::Arm { self.arm_modes.mode_at(&self.bin, va).or(self.mode) } else { self.mode }
    }

    /// Decode the instruction at `va`. An ARM instruction the decoder doesn't know is one of
    /// [`crate::Kind::Undecoded`], which keeps its place.
    pub fn decode(&self, va: u64, fmt: bool) -> Option<Insn> {
        let mode = self.mode_at(va)?;
        let bytes = self.read(va, mode.max_insn_len())?;
        decode(mode, bytes, va, fmt).or_else(|| undecoded(mode, bytes, va))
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
