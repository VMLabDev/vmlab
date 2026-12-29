use super::*;
use crate::spirv::{Module, Type, instructions, num, u16_type, u32_type};

/// A module with a private variable, a value from outside and a variable that
/// the function writes for others to read.
struct Try {
    m: Module,
    var: Id,
    given: Id,
    out: Id,
}

impl Try {
    fn new() -> Try {
        let mut m = Module::new();
        let t = u32_type();
        let var = m.variable(num::SC_PRIVATE, &t);
        let given = m.variable(num::SC_INPUT, &t);
        let out = m.variable(num::SC_OUTPUT, &t);
        Try { m, var, given, out }
    }
    fn load(&mut self, from: Id) -> Id {
        self.m.emit(op::LOAD, &u32_type(), &[from])
    }
    fn store(&mut self, to: Id, value: Id) {
        self.m.emit_void(op::STORE, &[to, value]);
    }
    fn add(&mut self, a: Id, b: Id) -> Id {
        self.m.emit(op::I_ADD, &u32_type(), &[a, b])
    }
    /// A branch on `given`: `way` writes the code of each side.
    fn either(&mut self, mut way: impl FnMut(&mut Try, bool)) {
        let x = self.load(self.given);
        let zero = self.m.constant_u32(0);
        let c = self.m.emit(op::I_EQUAL, &Type::Bool, &[x, zero]);
        let [yes, no, end] = [(); 3].map(|()| self.m.id());
        self.m.emit_void(op::SELECTION_MERGE, &[end, 0]);
        self.m.emit_void(op::BRANCH_CONDITIONAL, &[c, yes, no]);
        for (label, side) in [(yes, true), (no, false)] {
            self.m.label(label);
            way(self, side);
            self.m.emit_void(op::BRANCH, &[end]);
        }
        self.m.label(end);
    }
    /// The operations of the finished function on one of the variables, or
    /// with the opcode `also`.
    fn left(self, also: u16) -> Vec<Vec<u32>> {
        let on = [self.var, self.given, self.out];
        let words = self.m.finish(num::MODEL_GL_COMPUTE, &[], &[]);
        let all = instructions(&words).unwrap();
        let from = all.iter().position(|i| i[0] as u16 == op::FUNCTION);
        let kept = |i: &&&[u32]| match i[0] as u16 {
            op::LOAD => on.contains(&i[3]),
            op::STORE => on.contains(&i[1]),
            o => o == also,
        };
        let code = all[from.unwrap()..].iter();
        code.filter(kept).map(|i| i.to_vec()).collect()
    }
}

fn opcodes(left: &[Vec<u32>]) -> Vec<u16> {
    left.iter().map(|i| i[0] as u16).collect()
}

#[test]
fn a_known_value_takes_the_place_of_the_load() {
    let mut t = Try::new();
    let (var, given, out) = (t.var, t.given, t.out);
    let x = t.load(given);
    t.store(var, x);
    let y = t.load(var);
    t.store(out, y);
    let left = t.left(0);
    // The store into the variable is read by nothing then.
    assert_eq!(opcodes(&left), [op::LOAD, op::STORE]);
    assert_eq!(left[1][1..], [out, x]);
}

#[test]
fn a_value_passes_a_branch_that_leaves_it() {
    let mut t = Try::new();
    let (var, given, out) = (t.var, t.given, t.out);
    let x = t.load(given);
    t.store(var, x);
    t.either(|t, _| t.store(out, x));
    let y = t.load(var);
    t.store(out, y);
    let left = t.left(0);
    assert!(left.iter().all(|i| !i[1..].contains(&var)));
    assert_eq!(left.last().unwrap()[1..], [out, x]);
}

#[test]
fn a_value_that_one_way_changes_is_loaded() {
    let mut t = Try::new();
    let (var, given, out) = (t.var, t.given, t.out);
    let x = t.load(given);
    t.store(var, x);
    t.either(|t, side| {
        if side {
            let more = t.add(x, x);
            t.store(var, more);
        }
    });
    let y = t.load(var);
    t.store(out, y);
    let left = t.left(0);
    let stores = |i: &&Vec<u32>| i[0] as u16 == op::STORE && i[1] == var;
    assert_eq!(left.iter().filter(stores).count(), 2);
    assert_eq!(left.last().unwrap()[1..], [out, y]);
}

#[test]
fn a_value_that_a_loop_changes_is_loaded_in_each_round() {
    let mut t = Try::new();
    let (var, given, out) = (t.var, t.given, t.out);
    let x = t.load(given);
    t.store(var, x);
    let [head, body, next, end] = [(); 4].map(|()| t.m.id());
    t.m.emit_void(op::BRANCH, &[head]);
    t.m.label(head);
    let at = t.load(var);
    let c = t.m.emit(op::I_EQUAL, &Type::Bool, &[at, x]);
    t.m.emit_void(op::LOOP_MERGE, &[end, next, 0]);
    t.m.emit_void(op::BRANCH_CONDITIONAL, &[c, body, end]);
    t.m.label(body);
    let more = t.add(at, x);
    t.store(var, more);
    t.m.emit_void(op::BRANCH, &[next]);
    t.m.label(next);
    t.m.emit_void(op::BRANCH, &[head]);
    t.m.label(end);
    let y = t.load(var);
    t.store(out, y);
    let left = t.left(0);
    // Both stores and the load of the head stay. The one behind the loop has
    // the value that the head loaded.
    assert_eq!(
        opcodes(&left),
        [op::LOAD, op::STORE, op::LOAD, op::STORE, op::STORE]
    );
    assert_eq!(left[2][1..], [left[2][1], at, var]);
    assert_eq!(left[4][1..], [out, at]);
}

#[test]
fn a_store_that_the_next_one_covers_goes() {
    let mut t = Try::new();
    let (var, given, out) = (t.var, t.given, t.out);
    let x = t.load(given);
    let more = t.add(x, x);
    t.store(var, more);
    t.either(|t, side| {
        let own = t.m.constant_u32(u32::from(side));
        t.store(var, own);
    });
    let y = t.load(var);
    t.store(out, y);
    let left = t.left(op::I_ADD);
    assert!(!opcodes(&left).contains(&op::I_ADD));
    assert!(left.iter().all(|i| i[1..] != [var, more]));
    assert_eq!(left.last().unwrap()[1..], [out, y]);
}

#[test]
fn halves_taken_apart_and_joined_are_the_word() {
    let mut t = Try::new();
    let (given, out) = (t.given, t.out);
    let x = t.load(given);
    let by = t.m.constant_u32(16);
    let low = t.m.emit(op::U_CONVERT, &u16_type(), &[x]);
    let up = t.m.emit(op::SHIFT_RIGHT_LOGICAL, &u32_type(), &[x, by]);
    let high = t.m.emit(op::U_CONVERT, &u16_type(), &[up]);
    let low = t.m.emit(op::U_CONVERT, &u32_type(), &[low]);
    let high = t.m.emit(op::U_CONVERT, &u32_type(), &[high]);
    let high = t.m.emit(op::SHIFT_LEFT_LOGICAL, &u32_type(), &[high, by]);
    let word = t.m.emit(op::BITWISE_OR, &u32_type(), &[low, high]);
    t.store(out, word);
    let left = t.left(op::U_CONVERT);
    assert_eq!(opcodes(&left), [op::LOAD, op::STORE]);
    assert_eq!(left[1][2], x);
}

#[test]
fn a_word_cut_to_its_low_half_stays_cut() {
    let mut t = Try::new();
    let (given, out) = (t.given, t.out);
    let x = t.load(given);
    let low = t.m.emit(op::U_CONVERT, &u16_type(), &[x]);
    let wide = t.m.emit(op::U_CONVERT, &u32_type(), &[low]);
    t.store(out, wide);
    let left = t.left(op::U_CONVERT);
    assert_eq!(
        opcodes(&left),
        [op::LOAD, op::U_CONVERT, op::U_CONVERT, op::STORE]
    );
    assert_eq!(left[3][2], wide);
}

#[test]
fn an_operation_that_the_block_had_is_not_repeated() {
    let mut t = Try::new();
    let (given, out) = (t.given, t.out);
    // Two loads of what others can write are two loads.
    let (x, again) = (t.load(given), t.load(given));
    let one = t.add(x, x);
    let same = t.add(x, x);
    let other = t.add(again, x);
    for v in [one, same, other] {
        t.store(out, v);
    }
    let left = t.left(op::I_ADD);
    let count = |o| opcodes(&left).iter().filter(|x| **x == o).count();
    assert_eq!([op::LOAD, op::I_ADD, op::STORE].map(count), [2, 2, 3]);
}

#[test]
fn a_decorated_result_stays_and_a_lost_one_loses_its_decoration() {
    const NO_CONTRACTION: u32 = 42;
    let mut t = Try::new();
    let (given, out) = (t.given, t.out);
    let x = t.load(given);
    let (one, two, unused) = (t.add(x, x), t.add(x, x), t.add(x, x));
    for id in [one, two, unused] {
        t.m.decorate(id, NO_CONTRACTION, &[]);
    }
    t.store(out, one);
    t.store(out, two);
    let words = t.m.finish(num::MODEL_GL_COMPUTE, &[], &[]);
    let all = instructions(&words).unwrap();
    let marks = all.iter().filter(|i| i[0] as u16 == op::DECORATE);
    let marks: Vec<Id> = marks.map(|i| i[1]).collect();
    assert_eq!(marks, [one, two]);
    let adds = all.iter().filter(|i| i[0] as u16 == op::I_ADD);
    assert_eq!(adds.map(|i| i[2]).collect::<Vec<_>>(), [one, two]);
}

#[test]
fn an_array_that_a_computed_index_reads_is_left_alone() {
    let mut t = Try::new();
    let (given, out) = (t.given, t.out);
    let four = Type::Array(Box::new(u32_type()), 4);
    let array = t.m.variable(num::SC_PRIVATE, &four);
    let one = t.m.constant_u32(1);
    let place = t.m.place(&u32_type(), array, one);
    let x = t.load(given);
    t.store(place, x);
    let p = Type::Pointer(num::SC_PRIVATE, Box::new(u32_type()));
    let any = t.m.emit(op::ACCESS_CHAIN, &p, &[array, x]);
    let y = t.load(any);
    t.store(out, y);
    let words = t.m.finish(num::MODEL_GL_COMPUTE, &[], &[]);
    let all = instructions(&words).unwrap();
    let stores = all.iter().filter(|i| i[0] as u16 == op::STORE);
    let stores: Vec<_> = stores.map(|i| i[1..].to_vec()).collect();
    assert_eq!(stores, [[place, x], [out, y]]);
}

#[test]
fn a_function_with_an_unknown_operation_stays_as_it_is() {
    /// `OpUndef`, which the translator does not write.
    const UNDEF: u16 = 1;
    let mut t = Try::new();
    let (var, given, out) = (t.var, t.given, t.out);
    t.m.emit(UNDEF, &u32_type(), &[]);
    let x = t.load(given);
    t.store(var, x);
    let y = t.load(var);
    t.store(out, y);
    let left = t.left(UNDEF);
    let all = [UNDEF, op::LOAD, op::STORE, op::LOAD, op::STORE];
    assert_eq!(opcodes(&left), all);
}

#[test]
fn an_operation_is_reused_only_where_every_way_had_it() {
    let mut t = Try::new();
    let (given, out) = (t.given, t.out);
    let x = t.load(given);
    let first = t.add(x, x);
    t.store(out, first);
    let one = t.m.constant_u32(1);
    let mut own = Vec::new();
    t.either(|t, _| {
        let same = t.add(x, x);
        t.store(out, same);
        let more = t.add(x, one);
        t.store(out, more);
        own.push(more);
    });
    let behind = t.add(x, one);
    t.store(out, behind);
    let left = t.left(0);
    let stored = left.iter().filter(|i| i[0] as u16 == op::STORE);
    let stored: Vec<Id> = stored.map(|i| i[2]).collect();
    assert_eq!(stored, [first, first, own[0], first, own[1], behind]);
}

#[test]
fn an_operation_on_a_constant_that_changes_nothing_goes() {
    let mut t = Try::new();
    let (given, out) = (t.given, t.out);
    let x = t.load(given);
    let zero = t.m.constant_u32(0);
    let mut v = x;
    for o in [
        op::I_ADD,
        op::I_SUB,
        op::BITWISE_OR,
        op::SHIFT_LEFT_LOGICAL,
        op::SHIFT_RIGHT_LOGICAL,
    ] {
        v = t.m.emit(o, &u32_type(), &[v, zero]);
    }
    t.store(out, v);
    // Not the other way round.
    let less = t.m.emit(op::I_SUB, &u32_type(), &[zero, x]);
    t.store(out, less);
    let left = t.left(op::I_SUB);
    let all = [op::LOAD, op::STORE, op::I_SUB, op::STORE];
    assert_eq!(opcodes(&left), all);
    assert_eq!(left[1][2], x);
}

/// The value that is stored of the flush of the float that `make` makes of
/// a word, and the word of the float.
fn flushed(make: impl FnOnce(&mut Module, Id) -> Id) -> (Id, Id) {
    let mut t = Try::new();
    let (given, out) = (t.given, t.out);
    let x = t.load(given);
    let float = make(&mut t.m, x);
    let u = u32_type();
    let [exp, sign, zero] = [0x7f80_0000, 0x8000_0000, 0].map(|c| t.m.constant_u32(c));
    let bits = t.m.emit(op::BITCAST, &u, &[float]);
    let e = t.m.emit(op::BITWISE_AND, &u, &[bits, exp]);
    let small = t.m.emit(op::I_EQUAL, &Type::Bool, &[e, zero]);
    let least = t.m.emit(op::BITWISE_AND, &u, &[bits, sign]);
    let r = t.m.emit(op::SELECT, &u, &[small, least, bits]);
    t.store(out, r);
    (t.left(0).last().unwrap()[2], bits)
}

#[test]
fn a_float_that_is_never_denormal_is_not_flushed() {
    let f = Type::Float;
    let int = |m: &mut Module, x| m.emit(op::CONVERT_U_TO_F, &Type::Float, &[x]);
    let halves = |m: &mut Module, x| {
        let glsl = m.glsl();
        let two = Type::Vector(Box::new(Type::Float), 2);
        let two = m.emit(op::EXT_INST, &two, &[glsl, num::GLSL_UNPACK_HALF_2X16, x]);
        [0, 1].map(|i| m.emit(op::COMPOSITE_EXTRACT, &Type::Float, &[two, i]))
    };
    let (left, bits) = flushed(|m, x| {
        let x = int(m, x);
        let by = m.constant_f32(255.0);
        m.emit(op::F_DIV, &f, &[x, by])
    });
    assert_eq!(left, bits);
    let (left, bits) = flushed(|m, x| {
        let [a, b] = halves(m, x);
        let ab = m.emit(op::F_MUL, &f, &[a, b]);
        m.emit(op::F_SUB, &f, &[ab, a])
    });
    assert_eq!(left, bits);
    // Any float times a half, a tiny constant and a product of many halves.
    let (left, bits) = flushed(|m, x| {
        let a = halves(m, x)[0];
        let x = m.emit(op::BITCAST, &f, &[x]);
        m.emit(op::F_MUL, &f, &[a, x])
    });
    assert_ne!(left, bits);
    let (left, bits) = flushed(|m, x| {
        let x = int(m, x);
        let tiny = m.constant_f32(f32::MIN_POSITIVE / 2.0);
        m.emit(op::F_MUL, &f, &[x, tiny])
    });
    assert_ne!(left, bits);
    let (left, bits) = flushed(|m, x| {
        let a = halves(m, x)[0];
        (0..5).fold(a, |v, _| m.emit(op::F_MUL, &f, &[v, a]))
    });
    assert_ne!(left, bits);
}

#[test]
fn the_grain_of_a_float_is_its_last_bit() {
    for (v, n) in [
        (1.0f32, 0),
        (1024.0, -10),
        (0.75, 2),
        (-0.0, 0),
        (f32::MIN_POSITIVE, 126),
        (f32::from_bits(1), 149),
        (f32::from_bits(0x3f80_0001), 23),
    ] {
        assert_eq!(grain_of(v.to_bits()), Some(n), "{v}");
    }
    assert_eq!(grain_of(f32::INFINITY.to_bits()), None);
    assert_eq!(grain_of(f32::NAN.to_bits()), None);
}

#[test]
fn constants_are_computed_and_a_mask_of_every_bit_goes() {
    let mut t = Try::new();
    let (given, out) = (t.given, t.out);
    let x = t.load(given);
    let u = u32_type();
    let [three, mask, all] = [3, 0x7f, u32::MAX].map(|c| t.m.constant_u32(c));
    let three = t.m.emit(op::BITWISE_AND, &u, &[three, mask]);
    let none = t.m.emit(op::NOT, &u, &[all]);
    let zero = t.m.emit(op::BITWISE_AND, &u, &[x, none]);
    let v = t.m.emit(op::SHIFT_RIGHT_LOGICAL, &u, &[x, three]);
    let or = t.m.emit(op::BITWISE_OR, &u, &[v, zero]);
    // 29 bits: a mask of 29 is the value, and one of 7 is not.
    let most = t.m.constant_u32(u32::MAX >> 3);
    let same = t.m.emit(op::BITWISE_AND, &u, &[or, most]);
    t.store(out, same);
    let cut = t.m.emit(op::BITWISE_AND, &u, &[or, mask]);
    t.store(out, cut);
    // Seven bits pass 16, and 29 do not.
    for v in [cut, same] {
        let half = t.m.emit(op::U_CONVERT, &u16_type(), &[v]);
        let wide = t.m.emit(op::U_CONVERT, &u, &[half]);
        t.store(out, wide);
    }
    // A shift by the width has no value, and is left to the host.
    let far = t.m.constant_u32(32);
    let far = t.m.emit(op::SHIFT_LEFT_LOGICAL, &u, &[mask, far]);
    t.store(out, far);
    let left = t.left(op::BITWISE_AND);
    let stored = left.iter().filter(|i| i[0] as u16 == op::STORE);
    let stored: Vec<Id> = stored.map(|i| i[2]).collect();
    assert_eq!(stored[..3], [v, cut, cut]);
    assert!(![v, cut].contains(&stored[3]));
    assert_eq!(stored[4], far);
    assert_eq!(
        opcodes(&left)
            .iter()
            .filter(|o| **o == op::BITWISE_AND)
            .count(),
        1
    );
}

/// The branches, selections and labels of the function of `m`.
fn flow(m: Module) -> Vec<u16> {
    let words = m.finish(num::MODEL_GL_COMPUTE, &[], &[]);
    let all = instructions(&words).unwrap();
    let from = all
        .iter()
        .position(|i| i[0] as u16 == op::FUNCTION)
        .unwrap();
    let kinds = [
        op::LABEL,
        op::BRANCH,
        op::BRANCH_CONDITIONAL,
        op::SELECTION_MERGE,
        op::LOOP_MERGE,
    ];
    let code = all[from..].iter().map(|i| i[0] as u16);
    code.filter(|o| kinds.contains(o)).collect()
}

/// `store(given)` in a selection on `cond`, and a store behind it.
fn selected(t: &mut Try, cond: Id) {
    let (given, out) = (t.given, t.out);
    let [yes, end] = [(); 2].map(|()| t.m.id());
    t.m.emit_void(op::SELECTION_MERGE, &[end, 0]);
    t.m.emit_void(op::BRANCH_CONDITIONAL, &[cond, yes, end]);
    t.m.label(yes);
    let x = t.load(given);
    t.store(out, x);
    t.m.emit_void(op::BRANCH, &[end]);
    t.m.label(end);
    let one = t.m.constant_u32(1);
    t.store(out, one);
}

#[test]
fn a_selection_that_is_always_taken_is_its_code() {
    let whole = |float: bool| {
        let mut t = Try::new();
        let yes = t.m.constant_bool(true);
        let cond = if float {
            let zero = t.m.constant_f32(0.0);
            t.m.emit(op::F_ORD_EQUAL, &Type::Bool, &[zero, zero])
        } else {
            yes
        };
        selected(&mut t, cond);
        t
    };
    for float in [false, true] {
        assert_eq!(flow(whole(float).m), [op::LABEL]);
        // The code of the selection stays, in its order.
        let stores = whole(float).left(0);
        assert_eq!(opcodes(&stores), [op::LOAD, op::STORE, op::STORE]);
    }
}

#[test]
fn a_selection_that_is_not_always_taken_stays() {
    let mut t = Try::new();
    t.m.constant_bool(true);
    let no = t.m.constant_bool(false);
    selected(&mut t, no);
    let whole = [
        op::LABEL,
        op::SELECTION_MERGE,
        op::BRANCH_CONDITIONAL,
        op::LABEL,
        op::BRANCH,
        op::LABEL,
    ];
    assert_eq!(flow(t.m), whole);
}

#[test]
fn the_blocks_of_a_loop_stay() {
    let mut t = Try::new();
    let yes = t.m.constant_bool(true);
    let [header, start, latch, merge] = [(); 4].map(|()| t.m.id());
    t.m.emit_void(op::BRANCH, &[header]);
    t.m.label(header);
    t.m.emit_void(op::LOOP_MERGE, &[merge, latch, 0]);
    t.m.emit_void(op::BRANCH, &[start]);
    t.m.label(start);
    selected(&mut t, yes);
    t.m.emit_void(op::BRANCH, &[latch]);
    t.m.label(latch);
    let x = t.load(t.given);
    let zero = t.m.constant_u32(0);
    let again = t.m.emit(op::I_EQUAL, &Type::Bool, &[x, zero]);
    t.m.emit_void(op::BRANCH_CONDITIONAL, &[again, header, merge]);
    t.m.label(merge);
    // The first block, the header, the body with its selection, the next pass
    // and the end.
    let blocks = flow(t.m);
    assert_eq!(blocks.iter().filter(|o| **o == op::LABEL).count(), 5);
    assert!(!blocks.contains(&op::SELECTION_MERGE));
}
