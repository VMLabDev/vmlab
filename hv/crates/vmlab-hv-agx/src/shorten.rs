//! A clean-up of a finished function (card #3687, G1613).
//!
//! The translator writes each instruction of the guest by itself: it loads the
//! halves of its registers, joins them, computes, takes the result apart and
//! stores the halves. The host's compiler folds most of that by itself, so the
//! pass takes a third of the words of a long module but only 2 to 3 % of the work
//! of the driver (`card-3687.md`). The function is shortened like this:
//!
//! - a load of a `Private` variable whose value is known becomes that value, also
//!   where every way into the block brings the same one;
//! - a store that nothing reads goes, and so does a pure operation whose result
//!   nothing uses;
//! - a pure operation that the way to it had already, a value taken apart and
//!   joined again, a conversion there and back, and an operation on a constant that
//!   changes nothing become the value itself;
//! - so does the flush of a denormal where the value is never one;
//! - a selection whose condition is always true is the code in it alone, and a
//!   block that only the one ahead of it goes to is one with that.
//!
//! No other operation is moved, changed or left out: those on memory, images,
//! atomics, derivatives and barriers stay as they are, in their order. A function
//! with an operation that [`ids`] does not know is left as it is.

use crate::ids::{ById, IdMap, IdSet};
use crate::spirv::{Id, inst, num, op};
use std::collections::HashMap;
use std::ops::Range;

/// The most entries of the table of known values, one for each block and
/// variable. Past it the values are known only inside a block.
const MOST_KNOWN: usize = 1 << 22;
/// The passes: the second finds what the first one uncovers.
const PASSES: usize = 2;
/// The most rounds over the blocks until the known values stand still; each loop
/// in a loop takes one more. Past it no value is known at the start of a block.
const MOST_ROUNDS: usize = 64;

const OP_CONVERT_U_TO_PTR: u16 = 120;

/// What the pass has to know of the rest of the module.
pub(crate) struct Known<'a> {
    /// The scalar and vector variables of the class `Private`, and the arrays.
    pub private: &'a IdSet<Id>,
    /// The variables that nothing writes during the draw or dispatch.
    pub constant: &'a IdSet<Id>,
    /// The pointers to elements of private arrays, by array and index.
    pub places: &'a IdMap<(Id, Id), Id>,
    /// The types of the 16-bit and 32-bit unsigned integers and floats; 0 where
    /// the module has none.
    pub u16_type: Id,
    pub u32_type: Id,
    pub half_type: Id,
    pub float_type: Id,
    /// The constants false and true; 0 where the module has none.
    pub bools: [Id; 2],
}

/// What the pass adds to the module, and takes from it.
pub(crate) struct Adds<'a> {
    /// The decorations, without those of what is left out.
    pub annotations: &'a mut Vec<u32>,
    /// The constants and variables of the module, and the next free id.
    pub globals: &'a mut Vec<u32>,
    pub bound: &'a mut Id,
    /// The constants of at most 32 bits, by type and bits.
    pub constants: &'a mut HashMap<(Id, u32), Id>,
}

/// The least `n` for which a finite float of these bits is a multiple of
/// 2^-n; 0 for a zero, and `None` for an infinity or a NaN.
fn grain_of(bits: u32) -> Option<i32> {
    let (e, m) = ((bits >> 23 & 0xff) as i32, bits & 0x7f_ffff);
    match (e, m) {
        (0, 0) => Some(0),
        (255, _) => None,
        (0, _) => Some(149 - m.trailing_zeros() as i32),
        _ => Some(150 - e - (m | 1 << 23).trailing_zeros() as i32),
    }
}

/// The largest grain of a float that is never denormal: the smallest normal float
/// is 2^-126.
const NORMAL: i32 = 126;

/// The operands of `ins` that are ids and not its type or result: at most two
/// ranges. `None` for an operation whose layout is not known here.
fn ids(ins: &[u32]) -> Option<[Range<usize>; 2]> {
    let n = ins.len();
    let one = |r: Range<usize>| Some([r, 0..0]);
    match ins[0] as u16 {
        op::LABEL | op::BRANCH | op::RETURN | op::SELECTION_MERGE | op::LOOP_MERGE => one(0..0),
        // The vertices of a geometry shader.
        218 | 219 => one(0..0),
        op::BRANCH_CONDITIONAL => one(1..2),
        op::LOAD | op::COMPOSITE_EXTRACT => one(3..4),
        op::STORE => one(1..3),
        op::EXT_INST => Some([3..4, 5..n]),
        op::COMPOSITE_INSERT => one(3..5),
        // The mask of the operands of an image is no id.
        op::IMAGE_SAMPLE_IMPLICIT_LOD
        | op::IMAGE_SAMPLE_EXPLICIT_LOD
        | op::IMAGE_FETCH
        | op::IMAGE_READ => Some([3..5, 6..n.max(6)]),
        op::IMAGE_SAMPLE_DREF_IMPLICIT_LOD
        | op::IMAGE_SAMPLE_DREF_EXPLICIT_LOD
        | op::IMAGE_GATHER
        | op::IMAGE_DREF_GATHER => Some([3..6, 7..n.max(7)]),
        op::IMAGE_WRITE => Some([1..4, 5..n.max(5)]),
        op::ACCESS_CHAIN
        | op::COMPOSITE_CONSTRUCT
        | op::SAMPLED_IMAGE
        | op::IMAGE_QUERY_SIZE_LOD
        | op::IMAGE_QUERY_LOD
        | op::DPDX
        | op::DPDY
        | op::QUAD_SWAP => one(3..n),
        // The atomics with a result, and the two barriers.
        229 | 230 | 234 | 239 | 240 | 241 => one(3..n),
        224 | 225 => one(1..n),
        o if pure(o) => one(3..n),
        _ => None,
    }
}

/// Whether an operation that [`ids`] knows has a type and a result: its operands
/// are behind them then.
fn has_result(ins: &[u32]) -> bool {
    ids(ins).is_some_and(|[r, _]| r.start == 3)
}

/// Whether an operation only computes its result from its operands, all of them
/// ids: with the same operands it has the same result anywhere in a thread.
fn pure(o: u16) -> bool {
    matches!(
        o,
        op::COMPOSITE_CONSTRUCT
            | OP_CONVERT_U_TO_PTR
            | op::CONVERT_F_TO_U..=op::F_CONVERT
            | op::BITCAST..=op::F_DIV
            | op::F_MOD
            | op::IS_NAN
            | op::IS_INF
            | op::LOGICAL_OR..=op::F_ORD_GREATER_THAN_EQUAL
            | op::SHIFT_RIGHT_LOGICAL..=op::NOT
            | op::BIT_REVERSE
            | op::BIT_COUNT
            | op::FMA_KHR
    )
}

/// Whether an operation can go where nothing uses its result. As [`pure`], with
/// those that have an operand that is no id.
fn droppable(o: u16) -> bool {
    pure(o)
        || matches!(
            o,
            op::COMPOSITE_EXTRACT | op::COMPOSITE_INSERT | op::EXT_INST | op::ACCESS_CHAIN
        )
}

/// The function of a module while it is shortened: its instructions one after
/// the other, each at its first word, and the ids that stand for others.
struct Function<'a, 'b> {
    known: &'a Known<'a>,
    adds: Adds<'b>,
    /// The constants of at most 32 bits, with their types and bits.
    numbers: ById<(Id, u32)>,
    words: Vec<u32>,
    at: Vec<usize>,
    /// The variables whose loads and stores are all seen, numbered.
    tracked: ById<usize>,
    /// How many of them there are.
    variables: usize,
    /// The ids with a decoration: they stay the results of their operations.
    decorated: ById<()>,
    /// What stands for an id.
    same: ById<Id>,
}

/// The function as a pass has it so far, and where in it an id is made.
struct Made {
    at: ById<usize>,
    words: Vec<u32>,
}

impl Made {
    /// The instruction that makes `id`, by the words it has now.
    fn get(&self, id: &Id) -> Option<&[u32]> {
        let at = *self.at.get(id)?;
        Some(&self.words[at..at + (self.words[at] >> 16) as usize])
    }
}

/// A block: its instructions, and the blocks after it.
struct Block {
    code: Range<usize>,
    next: Vec<usize>,
}

impl Function<'_, '_> {
    fn is(&self, id: Id, bits: u32) -> bool {
        self.numbers.get(&id).is_some_and(|n| n.1 == bits)
    }

    fn id(&mut self) -> Id {
        *self.adds.bound += 1;
        *self.adds.bound - 1
    }

    fn constant(&mut self, t: Id, bits: u32) -> Id {
        if let Some(id) = self.adds.constants.get(&(t, bits)) {
            return *id;
        }
        let id = self.id();
        inst(self.adds.globals, op::CONSTANT, &[t, id, bits]);
        self.adds.constants.insert((t, bits), id);
        self.numbers.insert(id, (t, bits));
        id
    }

    fn ins(&self, k: usize) -> &[u32] {
        let at = self.at[k];
        &self.words[at..at + (self.words[at] >> 16) as usize]
    }

    /// The variable of a load, or of a store, that is tracked.
    fn variable(&self, ins: &[u32]) -> Option<usize> {
        let pointer = match ins[0] as u16 {
            op::LOAD if ins.len() == 4 => ins[3],
            op::STORE if ins.len() == 3 => ins[1],
            _ => return None,
        };
        self.tracked.get(&pointer).copied()
    }

    /// Number the variables that only loads and stores of the whole name.
    fn track(&mut self) {
        let arrays: IdMap<Id, Id> = self
            .known
            .places
            .iter()
            .map(|((array, _), p)| (*p, *array))
            .collect();
        let made: IdSet<Id> = arrays.values().copied().collect();
        // The start of the function makes the places from their arrays.
        let place = |ins: &[u32]| ins[0] as u16 == op::ACCESS_CHAIN && arrays.contains_key(&ins[2]);
        let mut lost = IdSet::default();
        for k in 0..self.at.len() {
            let ins = self.ins(k);
            if place(ins) {
                continue;
            }
            let whole = match ins[0] as u16 {
                op::LOAD if ins.len() == 4 => 3,
                op::STORE if ins.len() == 3 => 1,
                _ => 0,
            };
            for i in ids(ins).into_iter().flatten().flatten() {
                if i != whole || made.contains(&ins[i]) {
                    lost.insert(ins[i]);
                }
            }
        }
        let alone = self.known.private.iter().filter(|v| !made.contains(*v));
        let mut all: Vec<Id> = alone
            .chain(arrays.keys())
            .copied()
            .filter(|p| !lost.contains(p) && arrays.get(p).is_none_or(|a| !lost.contains(a)))
            .collect();
        all.sort_unstable();
        self.variables = all.len();
        self.tracked = all.into_iter().enumerate().map(|(n, p)| (p, n)).collect();
    }

    /// The blocks in their order, the first the start of the function.
    fn blocks(&self) -> Vec<Block> {
        let mut starts = vec![0];
        let mut of = IdMap::default();
        for k in 0..self.at.len() {
            let ins = self.ins(k);
            if ins[0] as u16 == op::LABEL {
                of.insert(ins[1], starts.len());
                starts.push(k);
            }
        }
        let end = |n: usize| starts.get(n + 1).copied().unwrap_or(self.at.len());
        (0..starts.len())
            .map(|n| {
                let code = starts[n]..end(n);
                let targets = match code.clone().last().map(|k| self.ins(k)) {
                    Some(i) if i[0] as u16 == op::BRANCH => &i[1..2],
                    Some(i) if i[0] as u16 == op::BRANCH_CONDITIONAL => &i[2..4],
                    _ => &[],
                };
                let next = targets.iter().filter_map(|t| of.get(t).copied()).collect();
                Block { code, next }
            })
            .collect()
    }

    /// The value of each tracked variable at the start of each block, 0 where
    /// it is not known: what every way into the block brings. A value that all
    /// ways bring was made on all of them, so its operation is ahead of the block
    /// on each way.
    fn known_at_start(&self, blocks: &[Block]) -> Vec<Vec<Id>> {
        let n = self.variables;
        if n.saturating_mul(blocks.len()) > MOST_KNOWN {
            return vec![Vec::new(); blocks.len()];
        }
        let mut before: Vec<Vec<usize>> = vec![Vec::new(); blocks.len()];
        for (from, b) in blocks.iter().enumerate() {
            for to in &b.next {
                before[*to].push(from);
            }
        }
        // What a block leaves in the variables that it names: `false` for a
        // load, which gives a value only to a variable that had none.
        let left: Vec<Vec<(usize, Id, bool)>> = blocks
            .iter()
            .map(|b| {
                let mut last: IdMap<usize, (Id, bool)> = IdMap::default();
                for k in b.code.clone() {
                    let ins = self.ins(k);
                    let Some(v) = self.variable(ins) else {
                        continue;
                    };
                    if ins[0] as u16 == op::STORE {
                        last.insert(v, (ins[2], true));
                    } else {
                        last.entry(v).or_insert((ins[2], false));
                    }
                }
                last.into_iter().map(|(v, (x, s))| (v, x, s)).collect()
            })
            .collect();
        let mut start = vec![vec![0; n]; blocks.len()];
        // `None`: no way to the end of the block is known yet.
        let mut end: Vec<Option<Vec<Id>>> = vec![None; blocks.len()];
        let mut again = true;
        let mut rounds = 0;
        while again {
            rounds += 1;
            if rounds > MOST_ROUNDS {
                return vec![Vec::new(); blocks.len()];
            }
            again = false;
            for b in 0..blocks.len() {
                let mut ways = before[b].iter().filter_map(|p| end[*p].as_ref());
                let mut at = match ways.next() {
                    Some(way) if b != 0 => way.clone(),
                    // Only the first block, and one that nothing reaches.
                    _ if before[b].is_empty() => vec![0; n],
                    _ => continue,
                };
                for way in ways {
                    for (x, y) in at.iter_mut().zip(way) {
                        if x != y {
                            *x = 0;
                        }
                    }
                }
                start[b].clone_from(&at);
                for &(v, x, stored) in &left[b] {
                    if stored || at[v] == 0 {
                        at[v] = x;
                    }
                }
                if end[b].as_ref() != Some(&at) {
                    end[b] = Some(at);
                    again = true;
                }
            }
        }
        start
    }

    /// What stands for `id` now.
    fn now(&self, mut id: Id) -> Id {
        while let Some(to) = self.same.get(&id) {
            id = *to;
        }
        id
    }

    /// One pass over the values.
    fn forward(&mut self) {
        let blocks = self.blocks();
        let start = self.known_at_start(&blocks);
        let above = above(&blocks);
        let mut made = Made {
            at: ById::new(),
            words: Vec::with_capacity(self.words.len()),
        };
        // The operations so far and the loads of constant memory, each with its
        // result and its block.
        let mut had: IdMap<Vec<u32>, (Id, usize)> = IdMap::default();
        let mut grains = ById::new();
        let mut widths = ById::new();
        let (mut ins, mut key) = (Vec::new(), Vec::new());
        for (b, block) in blocks.iter().enumerate() {
            let mut value = start[b].clone();
            value.resize(self.variables, 0);
            for k in block.code.clone() {
                ins.clear();
                ins.extend_from_slice(self.ins(k));
                for i in ids(&ins).into_iter().flatten().flatten() {
                    ins[i] = self.now(ins[i]);
                }
                let o = ins[0] as u16;
                if let Some(v) = self.variable(&ins) {
                    let has = self.now(value[v]);
                    if o == op::STORE {
                        if has == ins[2] {
                            continue;
                        }
                        value[v] = ins[2];
                    } else if has != 0 && !self.decorated.contains(&ins[2]) {
                        self.same.insert(ins[2], has);
                        continue;
                    } else {
                        value[v] = ins[2];
                        made.at.insert(ins[2], made.words.len());
                    }
                    made.words.extend_from_slice(&ins);
                    continue;
                }
                let constant = match o {
                    op::ACCESS_CHAIN => self.known.constant.contains(&ins[3]),
                    op::LOAD => made.get(&ins[3]).is_some_and(|p| {
                        p[0] as u16 == op::ACCESS_CHAIN && self.known.constant.contains(&p[3])
                    }),
                    _ => false,
                };
                if (pure(o) || constant) && !self.decorated.contains(&ins[2]) {
                    let same = self.identity(&ins, &made, &grains, &widths);
                    if let Some(x) = same.or_else(|| self.fold(&ins)) {
                        self.same.insert(ins[2], x);
                        continue;
                    }
                    key.clone_from(&ins);
                    key[2] = 0;
                    if let Some(&(x, at)) = had.get(&key)
                        && is_above(&above, at, b)
                    {
                        self.same.insert(ins[2], x);
                        continue;
                    }
                    had.insert(key.clone(), (ins[2], b));
                }
                if has_result(&ins) {
                    if let Some(grain) = self.grain(&ins, &made, &grains) {
                        grains.insert(ins[2], grain);
                    }
                    if ins[1] == self.known.u32_type {
                        let width = self.width(&ins, &made, &widths);
                        widths.insert(ins[2], width);
                    }
                    made.at.insert(ins[2], made.words.len());
                }
                made.words.extend_from_slice(&ins);
            }
        }
        self.set(made.words);
    }

    /// An `n` for which the float that `ins` makes is a multiple of 2^-n, where
    /// it is no infinity or NaN. A sum or product rounded to a float is still a
    /// multiple of what the exact one is.
    fn grain(&self, ins: &[u32], made: &Made, grains: &ById<i32>) -> Option<i32> {
        let known = self.known;
        let of = |id: Id| match self.numbers.get(&id) {
            Some((t, bits)) if *t == known.float_type => grain_of(*bits),
            Some((t, _)) if *t == known.half_type => Some(24),
            Some(_) => None,
            None => grains.get(&id).copied(),
        };
        let most = |ids: &[Id]| {
            let all: Option<Vec<i32>> = ids.iter().map(|id| of(*id)).collect();
            all?.into_iter().max()
        };
        let fma = |a: Id, b: Id, c: Id| Some((of(a)? + of(b)?).max(of(c)?));
        let o = ins[0] as u16;
        // The parts of a vector are each as fine as the finest.
        match o {
            op::COMPOSITE_EXTRACT => return of(ins[3]),
            op::COMPOSITE_CONSTRUCT => return most(&ins[3..]),
            op::EXT_INST if ins[4] == num::GLSL_UNPACK_HALF_2X16 => return Some(24),
            _ => {}
        }
        // A half is a multiple of the smallest one.
        if ins[1] == known.half_type {
            return Some(24);
        }
        if ins[1] != known.float_type {
            return None;
        }
        let grain = match o {
            op::F_CONVERT => {
                let from = made.get(&ins[3]).is_some_and(|i| i[1] == known.half_type);
                from.then_some(24)
            }
            op::CONVERT_S_TO_F | op::CONVERT_U_TO_F => Some(0),
            op::F_NEGATE => of(ins[3]),
            op::F_ADD | op::F_SUB => most(&ins[3..5]),
            op::F_MUL => Some(of(ins[3])? + of(ins[4])?),
            op::FMA_KHR => fma(ins[3], ins[4], ins[5]),
            op::SELECT => most(&ins[4..6]),
            // A multiple of 2^-n is 0 or at least that; divided by what is less than
            // 2^m it is at least 2^-(n + m), and a float has 24 bits from its
            // first one. One more for the error of the host.
            op::F_DIV => {
                let (_, by) = self.numbers.get(&ins[4])?;
                let e = (by >> 23 & 0xff) as i32;
                ((1..255).contains(&e)).then_some(of(ins[3])? + e - 126 + 25)
            }
            op::EXT_INST => match ins[4] {
                num::GLSL_ROUND_EVEN | num::GLSL_TRUNC | num::GLSL_FLOOR | num::GLSL_CEIL => {
                    Some(0)
                }
                num::GLSL_FABS => of(ins[5]),
                num::GLSL_FCLAMP | num::GLSL_NCLAMP => most(&ins[5..8]),
                num::GLSL_FMA => fma(ins[5], ins[6], ins[7]),
                // At least 2^-64.
                num::GLSL_INVERSE_SQRT => Some(64 + 25),
                _ => None,
            },
            _ => None,
        };
        // What is finer than that says nothing, and no sum of them overflows.
        grain.filter(|g| g.abs() <= NORMAL)
    }

    /// The id that has the value of `ins` already.
    fn identity(
        &self,
        ins: &[u32],
        made: &Made,
        grains: &ById<i32>,
        widths: &ById<u32>,
    ) -> Option<Id> {
        let known = self.known;
        let of = |id: Id, o: u16| made.get(&id).filter(|i| i[0] as u16 == o);
        let typed = |id: Id, t: Id| {
            let has = made.get(&id).map(|i| i[1]);
            t != 0 && has.or(self.numbers.get(&id).map(|n| n.0)) == Some(t)
        };
        // A 16-bit id widened, and the operand of a shift by 16.
        let widened = |id: Id| {
            let i = of(id, op::U_CONVERT)?;
            (typed(i[3], known.u16_type) && i[1] == known.u32_type).then_some(i[3])
        };
        let by16 = |id: Id, o: u16| {
            let i = of(id, o)?;
            (self.is(i[4], 16) && i[1] == known.u32_type).then_some(i[3])
        };
        // The halves of which a 32-bit id is joined.
        let joined = |id: Id| {
            let i = of(id, op::BITWISE_OR)?;
            Some((
                widened(i[3])?,
                widened(by16(i[4], op::SHIFT_LEFT_LOGICAL)?)?,
            ))
        };
        // `id` where `ins` leaves it as it is.
        let left = |id: Id, does: bool| (does && typed(id, ins[1])).then_some(id);
        let zero = |id: Id| self.is(id, 0);
        let [no, yes] = known.bools;
        // The flush of a denormal (`flush_denormal` of the translator).
        let flush = || {
            let mask = |id: Id, bits: u32| {
                let i = of(id, op::BITWISE_AND)?;
                (self.is(i[4], bits) && i[3] == ins[5]).then_some(())
            };
            let small = of(ins[3], op::I_EQUAL)?;
            mask(small[3], 0x7f80_0000)?;
            mask(ins[4], 0x8000_0000)?;
            let float = of(ins[5], op::BITCAST)?[3];
            let normal = grains.get(&float).is_some_and(|g| *g <= NORMAL);
            left(ins[5], zero(small[4]) && normal)
        };
        let width = |id: Id| self.width_of(id, widths);
        let o = ins[0] as u16;
        match o {
            // A mask that has every bit of the value.
            op::BITWISE_AND if ins[1] == known.u32_type => {
                let whole = |x: Id, mask: Id| {
                    let mask = self.numbers.get(&mask)?.1;
                    left(x, mask.trailing_ones() >= width(x))
                };
                return whole(ins[3], ins[4]).or_else(|| whole(ins[4], ins[3]));
            }
            op::I_ADD | op::BITWISE_OR if zero(ins[3]) => return left(ins[4], true),
            op::I_ADD
            | op::I_SUB
            | op::BITWISE_OR
            | op::SHIFT_LEFT_LOGICAL
            | op::SHIFT_RIGHT_LOGICAL
                if zero(ins[4]) =>
            {
                return left(ins[3], true);
            }
            op::U_LESS_THAN if zero(ins[4]) => return (no != 0).then_some(no),
            op::LOGICAL_OR if no != 0 && ins[3] == no => return Some(ins[4]),
            op::LOGICAL_OR if no != 0 && ins[4] == no => return Some(ins[3]),
            op::LOGICAL_AND if yes != 0 && ins[3] == yes => return Some(ins[4]),
            op::LOGICAL_AND if yes != 0 && ins[4] == yes => return Some(ins[3]),
            op::SELECT if ins[4] == ins[5] || yes != 0 && ins[3] == yes => return Some(ins[4]),
            op::SELECT if no != 0 && ins[3] == no => return Some(ins[5]),
            op::SELECT if ins[1] == known.u32_type => return flush(),
            _ => {}
        }
        match o {
            // There and back.
            op::BITCAST => {
                let from = of(ins[3], op::BITCAST)?[3];
                typed(from, ins[1]).then_some(from)
            }
            op::U_CONVERT if ins[1] == known.u32_type => {
                let i = of(ins[3], op::U_CONVERT)?;
                left(i[3], i[1] == known.u16_type && width(i[3]) <= 16)
            }
            op::U_CONVERT if ins[1] == known.u16_type => widened(ins[3])
                .or_else(|| Some(joined(ins[3])?.0))
                .or_else(|| Some(joined(by16(ins[3], op::SHIFT_RIGHT_LOGICAL)?)?.1)),
            // The two halves of one 32-bit id.
            op::BITWISE_OR if ins[1] == known.u32_type => {
                let low = widened(ins[3])?;
                let high = by16(ins[4], op::SHIFT_LEFT_LOGICAL)?;
                let whole = of(low, op::U_CONVERT)?[3];
                // Cut to 16 bits between the shifts or not.
                let high = match widened(high) {
                    Some(half) => of(half, op::U_CONVERT)?[3],
                    None => high,
                };
                let upper = by16(high, op::SHIFT_RIGHT_LOGICAL)?;
                (upper == whole && typed(whole, known.u32_type)).then_some(whole)
            }
            _ => None,
        }
    }

    /// The most bits that the 32-bit integer `id` has.
    fn width_of(&self, id: Id, widths: &ById<u32>) -> u32 {
        match self.numbers.get(&id) {
            Some((_, bits)) => 32 - bits.leading_zeros(),
            None => widths.get(&id).copied().unwrap_or(32),
        }
    }

    /// The most bits that the 32-bit integer has which `ins` makes.
    fn width(&self, ins: &[u32], made: &Made, widths: &ById<u32>) -> u32 {
        let of = |id: Id| self.width_of(id, widths);
        let by = |id: Id| self.numbers.get(&id).map(|n| n.1);
        match ins[0] as u16 {
            op::U_CONVERT => {
                let from = made.get(&ins[3]).map(|i| i[1]);
                let half = from.is_some_and(|t| t == self.known.u16_type);
                if half { 16 } else { 32 }
            }
            op::BITWISE_AND => of(ins[3]).min(of(ins[4])),
            op::BITWISE_OR | op::BITWISE_XOR => of(ins[3]).max(of(ins[4])),
            op::SHIFT_RIGHT_LOGICAL => match by(ins[4]) {
                Some(by) if by < 32 => of(ins[3]).saturating_sub(by),
                _ => of(ins[3]),
            },
            op::SHIFT_LEFT_LOGICAL => match by(ins[4]) {
                Some(by) if by < 32 => (of(ins[3]) + by).min(32),
                _ => 32,
            },
            op::SELECT => of(ins[4]).max(of(ins[5])),
            _ => 32,
        }
    }

    /// The constant that `ins` makes of constants, all of 32 bits, or of two
    /// zeros: the guest writes "always" as 0 = 0 of floats.
    fn fold(&mut self, ins: &[u32]) -> Option<Id> {
        let known = self.known;
        if ins[0] as u16 == op::F_ORD_EQUAL && self.is(ins[3], 0) && self.is(ins[4], 0) {
            return Some(known.bools[1]).filter(|id| *id != 0);
        }
        let number = |id: Id| {
            let (t, bits) = self.numbers.get(&id)?;
            (*t == known.u32_type).then_some(*bits)
        };
        let o = ins[0] as u16;
        if ins.len() == 4 {
            let a = number(ins[3])?;
            return match o {
                op::U_CONVERT if ins[1] == known.u16_type => {
                    Some(self.constant(ins[1], a & 0xffff))
                }
                op::NOT if ins[1] == known.u32_type => Some(self.constant(ins[1], !a)),
                _ => None,
            };
        }
        if ins.len() != 5 {
            return None;
        }
        let of = [ins[3], ins[4]].map(number);
        if o == op::BITWISE_AND && ins[1] == known.u32_type && of.contains(&Some(0)) {
            return Some(self.constant(ins[1], 0));
        }
        let [Some(a), Some(b)] = of else {
            return None;
        };
        let is = match o {
            op::I_EQUAL => Some(a == b),
            op::I_NOT_EQUAL => Some(a != b),
            op::U_GREATER_THAN => Some(a > b),
            op::U_GREATER_THAN_EQUAL => Some(a >= b),
            op::U_LESS_THAN => Some(a < b),
            op::U_LESS_THAN_EQUAL => Some(a <= b),
            _ => None,
        };
        if let Some(is) = is {
            let id = known.bools[usize::from(is)];
            return (id != 0).then_some(id);
        }
        if ins[1] != known.u32_type {
            return None;
        }
        let bits = match o {
            op::I_ADD => a.wrapping_add(b),
            op::I_SUB => a.wrapping_sub(b),
            op::I_MUL => a.wrapping_mul(b),
            op::BITWISE_AND => a & b,
            op::BITWISE_OR => a | b,
            op::BITWISE_XOR => a ^ b,
            // A shift by 32 or more has no value.
            op::SHIFT_LEFT_LOGICAL => a.checked_shl(b)?,
            op::SHIFT_RIGHT_LOGICAL => a.checked_shr(b)?,
            _ => return None,
        };
        Some(self.constant(ins[1], bits))
    }

    /// Take the function apart again after a change.
    fn set(&mut self, words: Vec<u32>) {
        self.words = words;
        self.at.clear();
        let mut at = 0;
        while at < self.words.len() {
            self.at.push(at);
            at += (self.words[at] >> 16).max(1) as usize;
        }
    }

    /// Take the selections away whose condition is always true, and join the
    /// blocks that only follow one another.
    fn straighten(&mut self) {
        let always = self.known.bools[1];
        let mut out = Vec::with_capacity(self.words.len());
        let mut k = 0;
        while k < self.at.len() {
            let ins = self.ins(k);
            k += 1;
            if ins[0] as u16 == op::SELECTION_MERGE && k < self.at.len() {
                let end = self.ins(k);
                let whole = end[0] as u16 == op::BRANCH_CONDITIONAL && end[3] == ins[1];
                if whole && always != 0 && end[1] == always {
                    inst(&mut out, op::BRANCH, &[end[2]]);
                    k += 1;
                    continue;
                }
            }
            out.extend_from_slice(ins);
        }
        self.set(out);
        // How often each block is named: by a branch, or twice as the end or the
        // next pass of a construct, which it has to stay.
        let mut named: IdMap<Id, usize> = IdMap::default();
        for k in 0..self.at.len() {
            let ins = self.ins(k);
            let (blocks, times): (&[u32], usize) = match ins[0] as u16 {
                op::BRANCH => (&ins[1..], 1),
                op::BRANCH_CONDITIONAL => (&ins[2..4], 2),
                op::SELECTION_MERGE => (&ins[1..2], 2),
                op::LOOP_MERGE => (&ins[1..3], 2),
                _ => (&[], 0),
            };
            for b in blocks {
                *named.entry(*b).or_default() += times;
            }
        }
        let mut gone = vec![false; self.at.len()];
        for k in 0..self.at.len().saturating_sub(1) {
            let (ins, next) = (self.ins(k), self.ins(k + 1));
            let follows = ins[0] as u16 == op::BRANCH && next[0] as u16 == op::LABEL;
            // The branch behind `OpLoopMerge` ends the header of the loop.
            let header = k > 0 && self.ins(k - 1)[0] as u16 == op::LOOP_MERGE;
            if follows && !header && ins[1] == next[1] && named[&next[1]] == 1 {
                gone[k..k + 2].fill(true);
            }
        }
        self.keep(|k, _| !gone[k]);
    }

    /// Leave out the stores that nothing reads.
    fn drop_stores(&mut self) {
        let blocks = self.blocks();
        let n = self.variables;
        if n.saturating_mul(blocks.len()) > MOST_KNOWN {
            return;
        }
        // The variables that are read from the start of a block on.
        let mut read = vec![vec![false; n]; blocks.len()];
        let mut gone = vec![false; self.at.len()];
        let mut last = false;
        // The set of what is read only grows, so this ends.
        loop {
            let mut again = false;
            for (b, block) in blocks.iter().enumerate().rev() {
                let mut live = vec![false; n];
                for to in &block.next {
                    for (x, y) in live.iter_mut().zip(&read[*to]) {
                        *x |= y;
                    }
                }
                for k in block.code.clone().rev() {
                    let ins = self.ins(k);
                    if let Some(v) = self.variable(ins) {
                        let store = ins[0] as u16 == op::STORE;
                        if last && store && !live[v] {
                            gone[k] = true;
                        }
                        live[v] = !store;
                    }
                }
                if read[b] != live {
                    read[b] = live;
                    again = true;
                }
            }
            if last {
                break;
            }
            last = !again;
        }
        self.keep(|k, _| !gone[k]);
    }

    /// Leave out the operations whose results nothing uses.
    fn drop_unused(&mut self) {
        let mut used = ById::new();
        let mut gone = vec![false; self.at.len()];
        // An operation is behind those that make its operands, in the order of
        // the code: a block is behind the ones that it depends on.
        for k in (0..self.at.len()).rev() {
            let ins = self.ins(k);
            let o = ins[0] as u16;
            let can = droppable(o) || o == op::LOAD && self.variable(ins).is_some();
            if can && !used.contains(&ins[2]) {
                gone[k] = true;
                continue;
            }
            for i in ids(ins).into_iter().flatten().flatten() {
                used.insert(ins[i], ());
            }
        }
        self.keep(|k, _| !gone[k]);
    }

    fn keep(&mut self, keep: impl Fn(usize, &[u32]) -> bool) {
        let mut out = Vec::with_capacity(self.words.len());
        for k in 0..self.at.len() {
            let ins = self.ins(k);
            if keep(k, ins) {
                out.extend_from_slice(ins);
            }
        }
        self.set(out);
    }
}

/// The block next above each one on every way from the start; itself for the
/// first and for one that nothing reaches. Each block is behind those above it
/// in the code, as SPIR-V has it.
fn above(blocks: &[Block]) -> Vec<usize> {
    let mut before: Vec<Vec<usize>> = vec![Vec::new(); blocks.len()];
    for (from, b) in blocks.iter().enumerate() {
        for to in &b.next {
            before[*to].push(from);
        }
    }
    let mut up: Vec<Option<usize>> = vec![None; blocks.len()];
    up[0] = Some(0);
    let mut again = true;
    while again {
        again = false;
        for b in 1..blocks.len() {
            let mut to: Option<usize> = None;
            for &p in &before[b] {
                if up[p].is_none() || p >= b && to.is_none() {
                    continue;
                }
                to = Some(to.map_or(p, |mut x| {
                    let mut y = p;
                    while x != y {
                        // The later one is not above the other.
                        let later = if x > y { &mut x } else { &mut y };
                        *later = up[*later].unwrap_or(0);
                    }
                    x
                }));
            }
            if to.is_some() && up[b] != to {
                up[b] = to;
                again = true;
            }
        }
    }
    up.into_iter()
        .enumerate()
        .map(|(b, u)| u.unwrap_or(b))
        .collect()
}

/// Whether the block `a` is `b` or on every way to it.
fn is_above(above: &[usize], a: usize, mut b: usize) -> bool {
    while b > a && above[b] < b {
        b = above[b];
    }
    a == b
}

/// Shorten the function `words`, what is behind its first label.
pub(crate) fn shorten(words: Vec<u32>, known: &Known, adds: Adds) -> Vec<u32> {
    let numbers = adds.constants.iter().map(|(n, id)| (*id, *n)).collect();
    let mut f = Function {
        known,
        adds,
        numbers,
        words: Vec::new(),
        at: Vec::new(),
        tracked: ById::new(),
        variables: 0,
        decorated: ById::new(),
        same: ById::new(),
    };
    f.set(words);
    if !(0..f.at.len()).all(|k| ids(f.ins(k)).is_some()) {
        return f.words;
    }
    let marks = std::mem::take(f.adds.annotations);
    let marks = crate::spirv::split(&marks);
    f.decorated = marks.iter().map(|m| (m[1], ())).collect();
    let results = |f: &Function| -> IdSet<Id> {
        let with = |k: usize| droppable(f.ins(k)[0] as u16) || f.ins(k)[0] as u16 == op::LOAD;
        (0..f.at.len())
            .filter(|k| with(*k))
            .map(|k| f.ins(k)[2])
            .collect()
    };
    let before = results(&f);
    f.track();
    for _ in 0..PASSES {
        f.forward();
        f.straighten();
        f.drop_stores();
        f.drop_unused();
    }
    let after = results(&f);
    for m in marks {
        if !before.contains(&m[1]) || after.contains(&m[1]) {
            inst(f.adds.annotations, m[0] as u16, &m[1..]);
        }
    }
    f.words
}

#[cfg(test)]
#[path = "shorten_tests.rs"]
mod tests;
