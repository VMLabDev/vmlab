//! GZ17: the subgroup instructions of SPIR-V in the executor, so that the
//! harness of GD16 can run a GLSL kernel with subgroup operations as the
//! reference of its translation.
//!
//! The executor's subgroup is the AGX one of GD13: 32 invocations in the
//! order of `LocalInvocationIndex`. An invocation that meets a non-uniform
//! group instruction stops there with its operands (as at a barrier), and
//! the dispatch computes the result for every invocation of the same
//! subgroup stopped at the same instruction, which are the active ones. The
//! others are inactive: they are elsewhere in the program, or have ended.
//! This is the reconvergence of structured control flow that the kernels of
//! the harness are written for; a kernel whose invocations meet one
//! instruction in different iterations of a loop is outside it.
//!
//! The local group instructions (`OpGroupNonUniformBallotBitCount`,
//! `...BitExtract`, `...FindLSB`, `...FindMSB`, `OpGroupNonUniformInverseBallot`)
//! need only the invocation's own lane and run in place.

use super::{ExecError, Val, mask, sext};

pub(super) const ELECT: u16 = 333;
pub(super) const ALL: u16 = 334;
pub(super) const ANY: u16 = 335;
pub(super) const ALL_EQUAL: u16 = 336;
pub(super) const BROADCAST: u16 = 337;
pub(super) const BROADCAST_FIRST: u16 = 338;
pub(super) const BALLOT: u16 = 339;
pub(super) const INVERSE_BALLOT: u16 = 340;
pub(super) const BALLOT_BIT_EXTRACT: u16 = 341;
pub(super) const BALLOT_BIT_COUNT: u16 = 342;
pub(super) const BALLOT_FIND_LSB: u16 = 343;
pub(super) const BALLOT_FIND_MSB: u16 = 344;
pub(super) const SHUFFLE: u16 = 345;
pub(super) const SHUFFLE_XOR: u16 = 346;
pub(super) const SHUFFLE_UP: u16 = 347;
pub(super) const SHUFFLE_DOWN: u16 = 348;
const IADD: u16 = 349;
const FADD: u16 = 350;
const IMUL: u16 = 351;
const FMUL: u16 = 352;
const SMIN: u16 = 353;
const UMIN: u16 = 354;
const FMIN: u16 = 355;
const SMAX: u16 = 356;
const UMAX: u16 = 357;
const FMAX: u16 = 358;
const AND: u16 = 359;
const OR: u16 = 360;
const XOR: u16 = 361;
const LAND: u16 = 362;
const LOR: u16 = 363;
const LXOR: u16 = 364;
pub(super) const QUAD_BROADCAST: u16 = 365;
pub(super) const QUAD_SWAP: u16 = 366;

/// The subgroup built-ins: `SubgroupSize`, `NumSubgroups`, `SubgroupId`,
/// `SubgroupLocalInvocationId` and the five masks.
pub(super) const BUILTIN_SUBGROUP_SIZE: u32 = 36;
pub(super) const BUILTIN_NUM_SUBGROUPS: u32 = 38;
pub(super) const BUILTIN_SUBGROUP_ID: u32 = 40;
pub(super) const BUILTIN_SUBGROUP_LOCAL_ID: u32 = 41;
pub(super) const BUILTIN_SUBGROUP_EQ_MASK: u32 = 4416;
pub(super) const BUILTIN_SUBGROUP_LT_MASK: u32 = 4420;

/// The subgroup size of GD13.
pub(super) const SIZE: u32 = 32;
const SCOPE_SUBGROUP: u32 = 3;

/// Whether `opcode` is a group instruction that needs the other
/// invocations of its subgroup.
pub(super) fn is_exchange(opcode: u16) -> bool {
    matches!(opcode, ELECT..=BALLOT | SHUFFLE..=QUAD_SWAP)
}

/// Whether `opcode` is a group instruction the invocation computes alone.
pub(super) fn is_local(opcode: u16) -> bool {
    matches!(opcode, INVERSE_BALLOT..=BALLOT_FIND_MSB)
}

/// What an invocation stopped at a group instruction asks for.
#[derive(Clone, Debug)]
pub(super) struct Request {
    pub result: u32,
    pub opcode: u16,
    /// The group operation of an arithmetic instruction, and its cluster
    /// size.
    pub group_op: u32,
    pub cluster: u32,
    pub args: Vec<Val>,
}

/// The request of the group instruction with words `w` (after the opcode),
/// its ids resolved by `get`.
pub(super) fn request(
    opcode: u16,
    w: &[u32],
    get: &dyn Fn(u32) -> Result<Val, ExecError>,
) -> Result<Request, ExecError> {
    let scope = get(w[2])?.bits32();
    if scope != SCOPE_SUBGROUP {
        return Err(ExecError(format!(
            "a group instruction of scope {scope}, not the subgroup"
        )));
    }
    let arithmetic = matches!(opcode, IADD..=LXOR);
    let (group_op, ids) = if arithmetic {
        (w[3], &w[4..])
    } else {
        (0, &w[3..])
    };
    let mut args = Vec::new();
    let mut cluster = 0;
    for (n, id) in ids.iter().enumerate() {
        let v = get(*id)?;
        if arithmetic && n == 1 {
            cluster = v.bits32();
        } else {
            args.push(v);
        }
    }
    Ok(Request {
        result: w[1],
        opcode,
        group_op,
        cluster,
        args,
    })
}

fn mask_bits(v: &Val) -> u32 {
    match v {
        Val::Composite(p) => p.first().map_or(0, Val::bits32),
        v => v.bits32(),
    }
}

fn uvec4(m: u32) -> Val {
    let u = |x: u32| Val::Int {
        bits: u64::from(x),
        width: 32,
    };
    Val::Composite(vec![u(m), u(0), u(0), u(0)])
}

/// A local group instruction of the invocation at `lane`.
pub(super) fn local(
    opcode: u16,
    w: &[u32],
    lane: u32,
    get: &dyn Fn(u32) -> Result<Val, ExecError>,
) -> Result<Val, ExecError> {
    let uint = |x: u32| Val::Int {
        bits: u64::from(x),
        width: 32,
    };
    if opcode == BALLOT_BIT_COUNT {
        // The group operation is a literal before the value.
        request(INVERSE_BALLOT, &w[..3], get)?;
        let m = mask_bits(&get(w[4])?);
        let below = ((1u64 << lane) - 1) as u32;
        let m = match w[3] {
            0 => m,
            1 => m & (below | 1 << lane),
            2 => m & below,
            g => return Err(ExecError(format!("a ballot count of group operation {g}"))),
        };
        return Ok(uint(m.count_ones()));
    }
    let r = request(opcode, w, get)?;
    Ok(match opcode {
        INVERSE_BALLOT => Val::Bool(mask_bits(&r.args[0]) >> lane & 1 != 0),
        BALLOT_BIT_EXTRACT => {
            let i = r.args[1].bits32();
            Val::Bool(i < 32 && mask_bits(&r.args[0]) >> i & 1 != 0)
        }
        BALLOT_FIND_LSB => uint(mask_bits(&r.args[0]).trailing_zeros().min(31)),
        _ => uint(31u32.saturating_sub(mask_bits(&r.args[0]).leading_zeros())),
    })
}

fn identity(opcode: u16, like: &Val) -> Result<Val, ExecError> {
    Ok(match like {
        Val::Composite(p) => Val::Composite(
            p.iter()
                .map(|v| identity(opcode, v))
                .collect::<Result<_, _>>()?,
        ),
        Val::Bool(_) => Val::Bool(opcode == LAND),
        Val::Float(_) => Val::Float(match opcode {
            FADD => 0.0,
            FMUL => 1.0,
            FMIN => f32::INFINITY,
            _ => f32::NEG_INFINITY,
        }),
        Val::Int { width, .. } => {
            let w = *width;
            let bits = match opcode {
                IMUL => 1,
                SMIN => mask(w) >> 1,
                SMAX => 1 << (w - 1),
                UMIN | AND => mask(w),
                _ => 0,
            };
            Val::Int { bits, width: w }
        }
        v => return Err(ExecError(format!("a group operation on {v:?}"))),
    })
}

fn fold(opcode: u16, a: &Val, b: &Val) -> Result<Val, ExecError> {
    Ok(match (a, b) {
        (Val::Composite(x), Val::Composite(y)) => Val::Composite(
            x.iter()
                .zip(y)
                .map(|(a, b)| fold(opcode, a, b))
                .collect::<Result<_, _>>()?,
        ),
        (Val::Bool(x), Val::Bool(y)) => Val::Bool(match opcode {
            LAND => *x && *y,
            LOR => *x || *y,
            _ => *x != *y,
        }),
        (Val::Float(x), Val::Float(y)) => Val::Float(match opcode {
            FADD => x + y,
            FMUL => x * y,
            FMIN => x.min(*y),
            FMAX => x.max(*y),
            o => return Err(ExecError(format!("group operation {o} on floats"))),
        }),
        (Val::Int { bits: x, width }, Val::Int { bits: y, .. }) => {
            let w = *width;
            let (sx, sy) = (sext(*x, w), sext(*y, w));
            let bits = match opcode {
                IADD => x.wrapping_add(*y),
                IMUL => x.wrapping_mul(*y),
                SMIN => (sx.min(sy)) as u64,
                SMAX => (sx.max(sy)) as u64,
                UMIN => (*x & mask(w)).min(*y & mask(w)),
                UMAX => (*x & mask(w)).max(*y & mask(w)),
                AND => x & y,
                OR => x | y,
                XOR => x ^ y,
                o => return Err(ExecError(format!("group operation {o} on integers"))),
            } & mask(w);
            Val::Int { bits, width: w }
        }
        (a, b) => return Err(ExecError(format!("a group operation on {a:?} and {b:?}"))),
    })
}

/// The results of one group instruction for the invocations of one
/// subgroup stopped at it: each by its lane, in lane order.
pub(super) fn resolve(members: &[(u32, &Request)]) -> Result<Vec<Val>, ExecError> {
    let first = members
        .iter()
        .map(|(l, _)| *l)
        .min()
        .ok_or_else(|| ExecError("a group instruction with no invocation".into()))?;
    let value_of = |lane: u32| -> Val {
        members
            .iter()
            .find(|(l, _)| *l == lane)
            .map_or(Val::Undef, |(_, r)| r.args[0].clone())
    };
    let ballot = |pred: &dyn Fn(&Request) -> bool| -> u32 {
        members
            .iter()
            .filter(|(_, r)| pred(r))
            .fold(0, |m, (l, _)| m | 1 << l)
    };
    let opcode = members[0].1.opcode;
    let mut out = Vec::with_capacity(members.len());
    for &(lane, r) in members {
        let v = match opcode {
            ELECT => Val::Bool(lane == first),
            ALL => Val::Bool(members.iter().all(|(_, r)| r.args[0] == Val::Bool(true))),
            ANY => Val::Bool(members.iter().any(|(_, r)| r.args[0] == Val::Bool(true))),
            ALL_EQUAL => Val::Bool(members.iter().all(|(_, o)| o.args[0] == r.args[0])),
            BROADCAST => value_of(r.args[1].bits32()),
            BROADCAST_FIRST => value_of(first),
            BALLOT => uvec4(ballot(&|r| r.args[0] == Val::Bool(true))),
            SHUFFLE => value_of(r.args[1].bits32()),
            SHUFFLE_XOR => value_of(lane ^ r.args[1].bits32()),
            SHUFFLE_UP => match lane.checked_sub(r.args[1].bits32()) {
                Some(l) => value_of(l),
                None => Val::Undef,
            },
            SHUFFLE_DOWN => value_of(lane.wrapping_add(r.args[1].bits32())),
            QUAD_BROADCAST => value_of((lane & !3) + (r.args[1].bits32() & 3)),
            QUAD_SWAP => {
                let x = match r.args[1].bits32() {
                    0 => 1,
                    1 => 2,
                    _ => 3,
                };
                value_of(lane ^ x)
            }
            op => {
                let cluster = match r.group_op {
                    0..=2 => SIZE,
                    3 => r.cluster.clamp(1, SIZE),
                    g => return Err(ExecError(format!("group operation {g}"))),
                };
                let mut acc = identity(op, &r.args[0])?;
                for (l, o) in members {
                    let take = match r.group_op {
                        0 => true,
                        1 => *l <= lane,
                        2 => *l < lane,
                        _ => l / cluster == lane / cluster,
                    };
                    if take {
                        acc = fold(op, &acc, &o.args[0])?;
                    }
                }
                acc
            }
        };
        out.push(v);
    }
    Ok(out)
}

/// The value of a subgroup built-in for the invocation at `index` of a
/// group of `threads`.
pub(super) fn builtin(b: u32, index: u32, threads: u32) -> Option<Val> {
    let uint = |x: u32| Val::Int {
        bits: u64::from(x),
        width: 32,
    };
    let lane = index % SIZE;
    Some(match b {
        BUILTIN_SUBGROUP_SIZE => uint(SIZE),
        BUILTIN_NUM_SUBGROUPS => uint(threads.div_ceil(SIZE)),
        BUILTIN_SUBGROUP_ID => uint(index / SIZE),
        BUILTIN_SUBGROUP_LOCAL_ID => uint(lane),
        BUILTIN_SUBGROUP_EQ_MASK..=BUILTIN_SUBGROUP_LT_MASK => {
            let below = ((1u64 << lane) - 1) as u32;
            let eq = 1u32 << lane;
            uvec4(match b - BUILTIN_SUBGROUP_EQ_MASK {
                0 => eq,
                1 => !below,
                2 => !below & !eq,
                3 => below | eq,
                _ => below,
            })
        }
        _ => return None,
    })
}
