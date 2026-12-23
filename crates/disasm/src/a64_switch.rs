//! arm64 switches: a jump to an address in the code plus a distance read from a table.
//!
//! What compilers write, with the check and the load of the table's address often further up:
//!
//! ```text
//! ldrsw x16, [x17, x16, lsl #2]; adr x17, .;     add x16, x17, x16;         br x16   clang for macOS
//! adr x10, case; ldrb w11, [x9, x8];             add x10, x10, x11, lsl #2; br x10   clang
//! adr x9, table; ldrsb x8, [x9, w10, uxtw];      add x8, x9, x8, lsl #2;    br x8    Visual C++
//! ldrh w0, [x0, w1, uxtw #1]; adr x1, case;      add x0, x1, w0, sxth #2;   br x0    GCC
//! ```

use crate::decode::{ArmConsts, Cond, Flow, IndexShift, Insn, Kind, MemOp, Op, Shift, canonical_reg};
use crate::image::Image;
use crate::program::JumpTable;
use std::collections::{BTreeMap, BTreeSet};

/// How far back a switch is read. The address of its table is often taken before the loop it stands in.
const MAX_PATH: usize = 96;

/// The code that ran before a computed jump, going back over the branches the scan has seen, and from which instruction
/// on no other way leads into it. Empty when the jump can't be a switch.
fn path_before(img: &Image, entry: u64, insns: &BTreeMap<u64, (u32, Flow)>, branches: &BTreeSet<(u64, u64)>, jmp: &Insn) -> (Vec<Insn>, usize) {
    let falls = |a: &u64| insns.get(a).is_some_and(|(_, f)| !f.ends_block() || matches!(f, Flow::Cond { .. }));
    let mut path = Vec::new();
    let mut alone = None;
    let mut at = jmp.addr;
    let mut target = jmp.reads.first();
    while path.len() < MAX_PATH && at != entry {
        // The first branch that skips code gives the shortest path, and one from further down goes round a loop.
        let from = |a: u64, b: u64| branches.range((at, a)..(at, b)).map(|branch| branch.1);
        let mut ways = from(0, at).chain(at.checked_sub(4).filter(falls)).chain(from(at, u64::MAX));
        let Some(before) = ways.next() else { break };
        if ways.next().is_some() {
            alone = alone.or(Some(path.len()));
        }
        let Some(i) = img.decode(before, false) else { break };
        // Most computed jumps are no switch but go to a function whose address was loaded: don't read on for those.
        if target.is_some_and(|t| i.writes.contains(t)) {
            if i.kind != Kind::Add || matches!(i.ops.last(), Some(Op::Imm(_))) {
                return (Vec::new(), 0);
            }
            target = None;
        }
        path.push(i);
        at = before;
    }
    path.reverse();
    let mut consts = ArmConsts::default();
    path.iter_mut().for_each(|i| consts.apply(i));
    let alone = alone.map_or(0, |n| path.len() - n);
    (path, alone)
}

/// Where the code keeps a value: in a register, by its full-width name, or in the stack frame.
#[derive(Clone, PartialEq)]
enum Place {
    Reg(String),
    Stack(String, i64),
}

fn reg(r: &str) -> Place {
    Place::Reg(canonical_reg(r))
}

/// The bits `mask` of what stands in `place`. An index has 32 bits at most: a larger one reaches no table, so a check of
/// `w3` counts for `x3` too.
#[derive(Clone, PartialEq)]
struct Kept {
    place: Place,
    mask: u32,
}

/// A value that an instruction only moves: where to, and what it was before.
fn moved(i: &Insn) -> Option<(Place, Kept)> {
    let slot = |m: &MemOp| m.base.clone().filter(|b| m.index.is_none() && matches!(b.as_str(), "sp" | "x29")).map(|b| Place::Stack(b, m.disp));
    let (to, place, mask) = match (i.mnemonic.as_str(), i.ops.as_slice()) {
        (_, [Op::Reg(to), Op::Reg(from)]) if i.kind == Kind::Mov => (reg(to), reg(from), u32::MAX),
        ("ldr" | "ldur", [Op::Reg(to), Op::Mem(m)]) => (reg(to), slot(m)?, u32::MAX),
        ("str" | "stur", [Op::Reg(from), Op::Mem(m)]) if i.writes.is_empty() => (slot(m)?, reg(from), u32::MAX),
        ("and", [Op::Reg(to), Op::Reg(from), Op::Imm(mask)]) => (reg(to), reg(from), *mask as u32),
        ("ubfm", [Op::Reg(to), Op::Reg(from), Op::Imm(0), Op::Imm(high @ 0..=31)]) => (reg(to), reg(from), u32::MAX >> (31 - high)),
        _ => return None,
    };
    Some((to, Kept { place, mask }))
}

/// What `kept` was before instruction `i`, which does the move `moved`; `None` when `i` made it.
fn before(kept: Kept, i: &Insn, moved: Option<&(Place, Kept)>) -> Option<Kept> {
    if let Some((_, from)) = moved.filter(|(to, _)| *to == kept.place) {
        return Some(Kept { place: from.place.clone(), mask: kept.mask & from.mask });
    }
    let stays = match &kept.place {
        Place::Reg(r) => !i.writes.contains(r) && !lost_in_call(i, r),
        // Another store can reach into the same bytes.
        Place::Stack(b, _) => !i.writes.contains(b) && !is_call(i) && !matches!(i.kind, Kind::Store | Kind::StorePair),
    };
    stays.then_some(kept)
}

fn is_call(i: &Insn) -> bool {
    matches!(i.flow, Flow::Call { .. } | Flow::IndirectCall { .. })
}

/// A call leaves nothing in the registers it may use for itself.
fn lost_in_call(i: &Insn, reg: &str) -> bool {
    is_call(i) && reg.strip_prefix('x').and_then(|n| n.parse().ok()).is_some_and(|n: u8| n < 19)
}

/// How many entries the table of a switch has, from the check that keeps the index in it. Every byte is
/// a valid distance, so nothing else says where the table ends. `path` is the code that runs every time before the
/// entry is read.
fn table_len(img: &Image, path: &[Insn], read: &Insn, index: &str) -> Option<u64> {
    let mut index = Kept { place: reg(index), mask: u32::MAX };
    // Values that a check holds down, with the number of them it lets through.
    let mut checked: Vec<(Kept, u64)> = Vec::new();
    // The flags let only values below the compared number come here, or that number too (1).
    let mut up_to: Option<u64> = None;
    let mut next = read.addr;
    for i in path.iter().rev() {
        let taken = std::mem::replace(&mut next, i.addr) != i.end();
        // `csel x16, x16, xzr, ls` makes 0 of an index that is too large.
        if let ("csel", [Op::Reg(to), Op::Reg(from), Op::Reg(zero), ..]) = (i.mnemonic.as_str(), i.ops.as_slice())
            && index.place == reg(to)
            && matches!(zero.as_str(), "xzr" | "wzr")
        {
            let word = u32::from_le_bytes(img.read(i.addr, 4)?.try_into().ok()?);
            up_to = match (word >> 12) & 0xf {
                3 => Some(0),
                9 => Some(1),
                _ => return None,
            };
            index.place = reg(from);
            continue;
        }
        let moved = moved(i);
        index = before(index, i, moved.as_ref())?;
        checked = checked.into_iter().filter_map(|(v, n)| Some((before(v, i, moved.as_ref())?, n))).collect();
        // A signed comparison lets negative numbers through, so it's no check, and a call leaves flags of its own.
        match (&i.cond, taken) {
            (Some(Cond::Above), false) | (Some(Cond::BelowEq), true) => up_to = Some(1),
            (Some(Cond::AboveEq), false) | (Some(Cond::Below), true) => up_to = Some(0),
            _ if is_call(i) => up_to = None,
            _ => {}
        }
        if i.sets_flags
            && let Some(more) = up_to.take()
            && let (Kind::Cmp | Kind::Sub, [_, Op::Reg(r), Op::Imm(n)]) = (i.kind, i.ops.as_slice())
        {
            let value = Kept { place: reg(r), mask: u32::MAX };
            // The check nearest to the read counts, and only a few other values are checked in between.
            if checked.len() < 8 && !checked.iter().any(|(v, _)| *v == value) {
                checked.push((value, u64::try_from(*n).ok()?.saturating_add(more)));
            }
        }
        // Some of the bits of a checked value make no larger number, and none above all of them set.
        if let Some((_, n)) = checked.iter().find(|(v, _)| v.place == index.place && index.mask & !v.mask == 0) {
            return Some((*n).min(u64::from(index.mask) + 1));
        }
    }
    None
}

/// The table of the switch that `jmp` jumps for, with the address its distances count from. `branches` has where
/// each branch in the function at `entry` leads to and where it stands, as far as the scan has come.
pub(crate) fn find(img: &Image, entry: u64, insns: &BTreeMap<u64, (u32, Flow)>, branches: &BTreeSet<(u64, u64)>, jmp: &Insn) -> Option<(JumpTable, u64)> {
    let (path, alone) = path_before(img, entry, insns, branches, jmp);
    let written = |before: usize, reg: &str| {
        let reg = canonical_reg(reg);
        let at = path.iter().take(before).rposition(|i| i.writes.contains(&reg) || lost_in_call(i, &reg))?;
        Some((at, path.get(at)?))
    };
    let address = |before: usize, reg: &str| {
        let (_, i) = written(before, reg)?;
        match (i.kind, i.ops.get(1)) {
            (Kind::Adr | Kind::Adrp, Some(Op::Addr(a))) => Some(*a),
            (Kind::Add | Kind::Mov, _) => i.refs.last().copied(),
            _ => None,
        }
    };
    let read = |before: usize, reg: &str| match written(before, reg)? {
        (at, i) if i.kind == Kind::Load && matches!(i.ops.get(1), Some(Op::Mem(m)) if m.index.is_some()) => Some((at, i)),
        _ => None,
    };
    let Some(Op::Reg(target)) = jmp.ops.first() else { return None };
    let (sum, add) = written(path.len(), target)?;
    let (Kind::Add, [_, Op::Reg(one), other]) = (add.kind, add.ops.as_slice()) else { return None };
    let (other, extend, amount) = match other {
        Op::Reg(r) => (r, Shift::Lsl, 0),
        Op::Shifted { reg, shift, amount } => (reg, *shift, *amount),
        _ => return None,
    };
    let (base, (at, load)) = match read(sum, other) {
        Some(l) => (one, l),
        // Either can be the distance when neither is shifted.
        None if extend == Shift::Lsl && amount == 0 => (other, read(sum, one)?),
        None => return None,
    };
    let base = address(sum, base)?;
    let [Op::Reg(entry), Op::Mem(m)] = load.ops.as_slice() else { return None };
    let narrow = entry.starts_with('w');
    let (size, sign) = match load.mnemonic.as_str() {
        "ldrb" => (1u8, Shift::Uxtb),
        "ldrsb" => (1, Shift::Sxtb),
        "ldrh" => (2, Shift::Uxth),
        "ldrsh" => (2, Shift::Sxth),
        "ldr" if narrow => (4, Shift::Uxtw),
        "ldrsw" => (4, Shift::Sxtw),
        _ => return None,
    };
    let scale = match m.index_shift {
        None => 0,
        Some(IndexShift { shift: Shift::Lsl | Shift::Uxtw | Shift::Sxtw, amount }) => amount,
        _ => return None,
    };
    if 1u64.checked_shl(scale.into()) != Some(size.into()) {
        return None;
    }
    let table = address(at, m.base.as_deref()?)?;
    let len = table_len(img, path.get(alone..at)?, load, m.index.as_deref()?).filter(|n| (1..=1024).contains(n))?;
    let len = usize::try_from(len).ok()? * usize::from(size);
    let bytes = img.read(table, len).filter(|b| b.len() == len)?;
    let mut targets = Vec::new();
    for e in bytes.chunks_exact(size.into()) {
        let mut v = extended(e.iter().rev().fold(0, |v, b| v << 8 | u64::from(*b)), sign)?;
        if narrow {
            v = extended(v, Shift::Uxtw)?;
        }
        targets.push(base.wrapping_add(extended(v, extend)?.checked_shl(amount.into())?));
    }
    targets.sort_unstable();
    targets.dedup();
    // The check gives the length, so an entry that leads nowhere means that this isn't the table.
    let table = JumpTable { site: jmp.addr, table, entry_size: size, targets };
    table.targets.iter().all(|&t| t % 4 == 0 && img.is_exec(t)).then_some((table, base))
}

/// A register's value after an extension.
fn extended(v: u64, how: Shift) -> Option<u64> {
    Some(match how {
        Shift::Lsl | Shift::Uxtx | Shift::Sxtx => v,
        Shift::Uxtb => u64::from(v as u8),
        Shift::Uxth => u64::from(v as u16),
        Shift::Uxtw => u64::from(v as u32),
        Shift::Sxtb => v as i8 as u64,
        Shift::Sxth => v as i16 as u64,
        Shift::Sxtw => v as i32 as u64,
        Shift::Lsr | Shift::Asr | Shift::Ror => return None,
    })
}
