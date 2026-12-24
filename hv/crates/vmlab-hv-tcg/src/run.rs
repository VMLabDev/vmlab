//! The run loop of compiled code without a guest (3b DESIGN.md G8f, R1):
//! what the loops of the aarch64 and the riscv64 cores do the same way
//! around the emitter of `vmlab-hv-tcg-jit`. A core gives its compiled
//! blocks as a `Block` and its block store as a `Store`, and keeps what
//! knows its guest: the lowering, the thunk, the fast TLB fill, the context
//! key and when the caches are dropped.
//!
//! - The entry into compiled code (`enter`): the context in the seat of a
//!   machine's vCPU or on the stack, the code entered, and what the run left
//!   in the context (the budget taken, the kick, the counts of chaining and
//!   of the fast TLB, the last block) read back, the exit code as an `Exit`.
//! - Chaining (`Links`): the link that an exit leaves for the next block of
//!   the loop (a jump that is not linked, a miss of the jump cache, a hit
//!   that the loop verifies), made when the next block is the one the exit
//!   reached, in the same context and under the same marks of the core.
//! - The jump cache (`serve`): a miss served from the block store, when the
//!   store has a current block with code at the PC.
//! - The block store (`Store`): which block the loop would run next.
//! - The replay check (`Block::checks`, `check_due`): the first runs of
//!   every compiled block are compared, one block alone; what is compared
//!   and how is the core's.
//!
//! Sources read: none beyond the design and this workspace.

use vmlab_hv_tcg_jit as jit;

/// A compiled block of a core: the tag that its code names in the context
/// (`jit::Chain::tag`).
pub trait Block {
    /// Its code, when the emitter took it.
    fn code(&self) -> Option<jit::Entry>;
    /// Its runs that the replay check compared.
    fn checks(&mut self) -> &mut u32;
}

/// The block store of a core, as a miss of the jump cache looks in it.
pub trait Store {
    /// What names a block: its PC or physical address and its context.
    type Key;
    type Block: Block;
    /// The block of `key` when the loop would run it next as it is: in the
    /// store, its code current for the bytes in memory now, and no check of
    /// it left.
    fn current(&self, key: &Self::Key) -> Option<&Self::Block>;
}

/// Serve a miss of the jump cache at `pc` in the context `context` from
/// `store` (3e card J10): the address of the code of its block of `key`,
/// filled into the jump cache, or 0, and the run leaves with `LOOKUP`.
/// `span`: the mapping that `pc` is fetched through (`jit::Jit::fill`).
#[inline]
pub fn serve<S: Store>(
    store: &S,
    jit: &jit::Jit,
    key: &S::Key,
    pc: u64,
    context: u64,
    span: u8,
) -> u64 {
    match store.current(key).and_then(Block::code) {
        Some(code) if jit.fill_shared(pc, context, span, &code) => code.address,
        _ => 0,
    }
}

/// Whether the replay check compares this run of `block`, one of its first
/// `runs`: then it is counted, and the core runs the block alone.
#[inline]
pub fn check_due<B: Block>(block: &mut B, runs: u32) -> bool {
    let checks = block.checks();
    if *checks < runs {
        *checks += 1;
        true
    } else {
        false
    }
}

/// The most instructions of one run: its count is a `u32`, and a seat
/// holds no more than `jit::seat::MOST`.
#[inline]
pub fn budget(budget: u64) -> i64 {
    budget.min(jit::seat::MOST).min(u64::from(u32::MAX)) as i64
}

/// How a run of compiled code left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    /// The end of a block that goes to no block itself.
    Done,
    /// The thunk ran the last instruction of the block, and the run left.
    Trapped,
    /// The head of the last block found the budget too small, or a kick.
    Budget,
    /// A hit of the jump cache, for the loop to verify.
    Verify,
    /// A miss of the jump cache.
    Lookup,
    /// A jump through the site that is not linked.
    Chain(usize),
    /// Any other code: what the thunk returned to leave the block.
    Left(u64),
}

impl Exit {
    #[inline]
    fn of(code: u64) -> Self {
        match code {
            jit::DONE => Self::Done,
            jit::TRAPPED => Self::Trapped,
            jit::BUDGET => Self::Budget,
            jit::VERIFY => Self::Verify,
            jit::LOOKUP => Self::Lookup,
            code if (jit::CHAIN..jit::CHAIN + jit::SITES as u64).contains(&code) => {
                Self::Chain((code - jit::CHAIN) as usize)
            }
            code => Self::Left(code),
        }
    }
}

/// What a run of compiled code left.
#[derive(Debug)]
pub struct Entered<B> {
    pub exit: Exit,
    /// The instructions that the heads of its blocks took and kept: a side
    /// exit of a superblock gives back those after it (`Context::refund`).
    pub taken: u32,
    /// A kick from another thread ended it.
    pub kicked: bool,
    /// Exits through a jump of `CHAIN` and hits of the jump cache.
    pub chained: u64,
    pub hits: u64,
    /// The loads and stores that its blocks made inline.
    pub accesses: u64,
    /// The block that ran last, which its code stored as it left. After
    /// `Exit::Lookup` it is the first one (`jit::LOOKUP`).
    pub last: *mut B,
}

impl<B: Block> Entered<B> {
    /// The link that the next block of the loop makes for this exit, at
    /// `pc` in the context `key`.
    #[inline]
    pub fn pending(&self, jit: &jit::Jit, pc: u64, key: u64) -> Option<Pending> {
        match self.exit {
            Exit::Verify => Some(Pending::Verify {
                pc,
                key,
                code: jit.jump_target(pc, key).unwrap_or(0),
            }),
            Exit::Lookup => Some(Pending::Lookup { pc, key }),
            // SAFETY: the last block of a run is alive (`enter`).
            Exit::Chain(site) => unsafe { (*self.last).code() }.map(|from| Pending::Site {
                from,
                site,
                pc,
                key,
            }),
            _ => None,
        }
    }
}

/// Run compiled code from `first`, whose code is `entry`, through every
/// block that its jumps and the jump cache reach, on `fresh`: the context
/// of `jit.context`, which the core fills further (the tables of its fast
/// TLB). A vCPU of a machine runs on its `seat`, where other threads kick
/// it; another run has the context on the stack. `bind` gets the context
/// before the code runs, for the environment of the core's thunk. `frame`
/// is the frame of `first`, or the one that every block of the vCPU works in
/// (`jit::Shape::shared`): no block then loads another.
///
/// # Safety
/// `entry` is current and was compiled from `first`, and `slots` are the
/// register slots that its shape names. While the code runs only it and the
/// thunk of `fresh` touch the frames and the slots. `frame` holds every word
/// that the shapes of the blocks name. Every block that a
/// linked jump or the jump cache reaches is alive: a core unlinks a block
/// before it drops it.
#[inline]
#[allow(clippy::too_many_arguments)]
pub unsafe fn enter<B: Block>(
    jit: &jit::Jit,
    first: *mut B,
    entry: &jit::Entry,
    slots: *mut u128,
    frame: *mut u64,
    mut fresh: jit::Context,
    seat: Option<&jit::seat::Seat>,
    bind: impl FnOnce(*mut jit::Context),
) -> Entered<B> {
    let budget = fresh.budget;
    fresh.block = first.cast();
    let mut local = None;
    let context: *mut jit::Context = match seat {
        Some(seat) => {
            seat.prepare(fresh);
            seat.context()
        }
        None => local.insert(fresh),
    };
    bind(context);
    // SAFETY: the caller's promise, and the context lives to the end of
    // the function; other threads touch only its budget, atomically.
    let code = unsafe { jit.enter(entry, context, slots, frame) };
    // SAFETY: as above, and no code runs on the context now.
    let (kicked, left) = unsafe { (jit::seat::kicked(context), jit::seat::left(context)) };
    // SAFETY: as above.
    let (chained, hits, accesses, last, refund) = unsafe {
        (
            (*context).chained,
            (*context).hits,
            (*context).accesses,
            (*context).block,
            (*context).refund,
        )
    };
    Entered {
        exit: Exit::of(code),
        taken: u32::try_from((budget - left).saturating_sub(refund as i64)).unwrap_or(u32::MAX),
        kicked,
        chained,
        hits,
        accesses,
        last: last.cast(),
    }
}

/// How a run of compiled code ended, for the link that the next block
/// makes (3e DESIGN.md H5, H6).
#[derive(Clone, Copy, Debug)]
pub enum Pending {
    /// The exit `site` of the code `from` has no link: the block at `pc`
    /// in the context of `key` is its target.
    Site {
        from: jit::Entry,
        site: usize,
        pc: u64,
        key: u64,
    },
    /// The jump cache had no entry for `pc` in the context of `key`.
    Lookup { pc: u64, key: u64 },
    /// The jump cache had an entry for `pc` in the context of `key`, with
    /// the code `code`, and did not take it (`Chain::verify`).
    Verify { pc: u64, key: u64, code: u64 },
}

/// The link that the next block makes, and the two marks of the core (its
/// epoch of code and of translation) at the exit that left it.
#[derive(Debug, Default)]
pub struct Links {
    pending: Option<Pending>,
    marks: (u64, u64),
    /// Hits of the jump cache that named other code than the loop runs.
    pub mismatches: u64,
}

impl Links {
    /// A run left `pending` under the marks `marks`.
    #[inline]
    pub fn leave(&mut self, pending: Option<Pending>, marks: (u64, u64)) {
        if pending.is_some() {
            self.marks = marks;
        }
        self.pending = pending;
    }

    /// The link left by the last run, which the next block makes or drops.
    #[inline]
    pub fn take(&mut self) -> Option<Pending> {
        self.pending.take()
    }

    /// The marks of the exit that left the last link.
    pub fn marks(&self) -> (u64, u64) {
        self.marks
    }

    /// Drop the link left: a block went or every link did.
    #[inline]
    pub fn forget(&mut self) {
        self.pending = None;
    }

    /// Drop the link left from the code `from`, which goes.
    #[inline]
    pub fn forget_from(&mut self, from: &jit::Entry) {
        if matches!(self.pending, Some(Pending::Site { from: left, .. }) if left == *from) {
            self.pending = None;
        }
    }

    /// Make the link `pending` for the block whose code `to` is current, at
    /// `pc` in the context `key`, under the marks `marks`: when the block is
    /// the one that the exit reached, in the same context and marks. `span`:
    /// the mapping that `pc` is fetched through (`jit::Jit::fill`).
    /// `Some(code)`: the jump cache named the code `code`, which is not
    /// `to`, and the core reports it.
    #[inline]
    #[allow(clippy::too_many_arguments)]
    pub fn link(
        &mut self,
        jit: &mut jit::Jit,
        pending: Pending,
        to: &jit::Entry,
        pc: u64,
        key: u64,
        marks: (u64, u64),
        span: u8,
    ) -> Option<u64> {
        if self.marks != marks {
            return None;
        }
        match pending {
            Pending::Site {
                from,
                site,
                pc: target,
                key: from_key,
            } if target == pc && from_key == key => {
                jit.link(&from, site, to);
            }
            Pending::Lookup {
                pc: target,
                key: from_key,
            } if target == pc && from_key == key => jit.fill(pc, key, span, to),
            Pending::Verify {
                pc: target,
                key: from_key,
                code,
            } if target != pc || from_key != key || code != to.address => {
                self.mismatches += 1;
                return Some(code);
            }
            _ => {}
        }
        None
    }
}
