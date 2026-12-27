//! #1912: a kernel's thread that runs past its budget of steps saves itself
//! and goes on in the next submission (GZ27h of `GZ27-REPORT.md`, F5).
//!
//! A launch of one thread that loops, such as dEQP's `commonPrograms` copy
//! of 16 MiB (G5), cannot be split into parts by groups, and #1882 bounds
//! each submission by a budget of a thread's steps. Before, a thread past
//! its budget was refused by name. Now a thread of a kernel that can save
//! itself does so at the end of a pass through a loop of its main part:
//!
//! - **The safe point** is the end of a pass in which the thread is still
//!   active, before the loop's latch: its registers then hold what the next
//!   pass starts from, its counter `r0l` is 0, and it has written all that
//!   the pass writes. A thread that is inactive at the end of the pass
//!   leaves the loop anyway, and the next loop around it saves it.
//! - **The record** of the thread, in the save area at [`PUSH_SAVE`] by
//!   the thread's place in the grid: [`SAVED`], the loop by its order in
//!   the main part, the 128 words of its registers, of which only the
//!   halves that it still reads are written and taken back (`live.rs`), and
//!   the words of its uniform registers. The thread then sets the word at [`STATUS_SAVED`]
//!   of the status buffer and stops as one past its budget does: it leaves
//!   every loop and writes nothing more.
//! - **The next submission** of the same launch has [`PUSH_RESUME`] set and
//!   runs a second module of the kernel, which alone has the way back
//!   ([`Bindings::resumes`](super::Bindings)). Few launches need it, and it
//!   is slow: a loop that can be entered with the values of a record keeps
//!   the host from seeing what is the same for all threads or in all
//!   passes. In the text recognition job of macOS it took 0.26 s of 2.12 s
//!   on the GPU though no thread saved itself (card #3221). A
//!   thread whose record is not [`SAVED`] returns at once: it finished in
//!   an earlier submission. A saved thread clears its record, runs the
//!   preamble, which writes only uniform registers, and then runs nothing
//!   of the main part until the pass of its loop starts: each loop on the
//!   way to it is entered, every other node is skipped. At the start of
//!   that pass it takes its registers back and goes on with a budget of
//!   steps of its own.
//!
//! Only a kernel whose threads are independent saves itself: no thread
//! group barrier, no exchange of GD13, no barrier of GD25, no local memory
//! and no imageblock, which a later submission would not see as the
//! thread's group left them. Nor does a kernel with a stack (GZ28f),
//! which the record does not hold. The renderer gives a save area only to a
//! kernel whose translation names its record's size
//! ([`Interface::resume_bytes`](super::Interface)), and a thread with no
//! save area is refused as before.

use super::kernel::{
    PUSH_GLOBAL, PUSH_RESUME, PUSH_SAVE, PUSH_STATUS, RECORD_HEADER_WORDS, Resume, SAVED,
    STATUS_SAVED, Way,
};
use super::{REG_HALVES, Tx, alu::u64_type, flow::Node};
use crate::spirv::{Id, Type, num, op, u16_type, u32_type};

const SC_PHYSICAL_STORAGE_BUFFER: u32 = 5349;
const OP_CONVERT_U_TO_PTR: u16 = 120;
const MEMORY_ACCESS_ALIGNED: u32 = 2;
const MEMORY_ACCESS_VOLATILE_ALIGNED: u32 = 1 | 2;

/// The bytes of a thread's record for a module of `uniform_halves`.
pub(super) fn record_bytes(uniform_halves: u32) -> u32 {
    4 * (RECORD_HEADER_WORDS + REG_HALVES / 2 + uniform_halves / 2)
}

/// The loops a tree holds, at any depth.
pub(super) fn count_loops(nodes: &[Node]) -> u32 {
    nodes
        .iter()
        .map(|n| match n {
            Node::Loop(body) => 1 + count_loops(body),
            _ => 0,
        })
        .sum()
}

impl Tx<'_> {
    /// The 32-bit word of device memory at `address`, a `u64`.
    fn word_ptr(&mut self, address: Id) -> Id {
        let ty = Type::Pointer(SC_PHYSICAL_STORAGE_BUFFER, Box::new(u32_type()));
        self.m.emit(OP_CONVERT_U_TO_PTR, &ty, &[address])
    }

    /// The address of word `w` of the thread's record.
    fn record_word(&mut self, r: Resume, w: u32) -> Id {
        let base = self.m.emit(op::LOAD, &u64_type(), &[r.record]);
        let at = self.m.constant_u64(4 * u64::from(w));
        self.m.emit(op::I_ADD, &u64_type(), &[base, at])
    }

    fn load_word(&mut self, address: Id) -> Id {
        let ptr = self.word_ptr(address);
        self.m
            .emit(op::LOAD, &u32_type(), &[ptr, MEMORY_ACCESS_ALIGNED, 4])
    }

    pub(super) fn store_word(&mut self, address: Id, value: Id) {
        let ptr = self.word_ptr(address);
        self.m
            .emit_void(op::STORE, &[ptr, value, MEMORY_ACCESS_VOLATILE_ALIGNED, 4]);
    }

    /// Open a selection on `cond`; [`Tx::close`] ends it.
    pub(super) fn when(&mut self, cond: Id) -> Id {
        let then = self.m.id();
        let merge = self.m.id();
        self.m.emit_void(op::SELECTION_MERGE, &[merge, 0]);
        self.m
            .emit_void(op::BRANCH_CONDITIONAL, &[cond, then, merge]);
        self.m.label(then);
        merge
    }

    pub(super) fn close(&mut self, merge: Id) {
        self.m.emit_void(op::BRANCH, &[merge]);
        self.m.label(merge);
    }

    /// At the start of a kernel that can save its threads, after the guard
    /// of the global size: the address of the thread's record, and in the
    /// module of a submission that resumes, the return of a thread that saved nothing
    /// and the loop of one that did.
    pub(super) fn resume_prologue(&mut self) {
        let w = u64_type();
        let u = u32_type();
        let b = Type::Bool;
        let c0 = self.m.constant_u64(0);
        let record = self.m.variable_init(num::SC_PRIVATE, &w, c0);
        // The thread's place: x + X * (y + Y * z), in threads of the grid.
        let mut at = None;
        for c in (0..3).rev() {
            let id = self.pixel(c);
            let id = self.m.emit(op::U_CONVERT, &w, &[id]);
            at = Some(match at {
                None => id,
                Some(outer) => {
                    let size = self.push_word(PUSH_GLOBAL + 8 * c);
                    let scaled = self.m.emit(op::I_MUL, &w, &[outer, size]);
                    self.m.emit(op::I_ADD, &w, &[scaled, id])
                }
            });
        }
        let place = at.expect("three axes");
        let bytes = self
            .m
            .constant_u64(u64::from(record_bytes(self.iface.uniform_halves)));
        let offset = self.m.emit(op::I_MUL, &w, &[place, bytes]);
        let save = self.push_word(PUSH_SAVE);
        let address = self.m.emit(op::I_ADD, &w, &[save, offset]);
        self.m.emit_void(op::STORE, &[record, address]);
        if !self.bindings.resumes {
            self.ks.resume = Some(Resume { record, way: None });
            return;
        }
        let no = self.m.constant_bool(false);
        let resuming = self.m.variable_init(num::SC_PRIVATE, &b, no);
        let z = self.m.constant_u32(0);
        let target = self.m.variable_init(num::SC_PRIVATE, &u, z);
        let r = Resume {
            record,
            way: Some(Way { resuming, target }),
        };
        let resume = self.push_word(PUSH_RESUME);
        let asked = self.m.emit(op::I_NOT_EQUAL, &b, &[resume, c0]);
        let has = self.m.emit(op::I_NOT_EQUAL, &b, &[save, c0]);
        let go = self.m.emit(op::LOGICAL_AND, &b, &[asked, has]);
        self.m.emit_void(op::STORE, &[resuming, go]);
        let merge = self.when(go);
        let first = self.record_word(r, 0);
        let state = self.load_word(first);
        let saved = self.m.constant_u32(SAVED);
        let done = self.m.emit(op::I_NOT_EQUAL, &b, &[state, saved]);
        let out = self.m.id();
        let on = self.m.id();
        self.m.emit_void(op::SELECTION_MERGE, &[on, 0]);
        self.m.emit_void(op::BRANCH_CONDITIONAL, &[done, out, on]);
        self.m.label(out);
        self.m.emit_void(op::RETURN, &[]);
        self.m.label(on);
        self.store_word(first, z);
        let second = self.record_word(r, 1);
        let k = self.load_word(second);
        self.m.emit_void(op::STORE, &[target, k]);
        self.close(merge);
        self.ks.resume = Some(r);
    }

    /// While the thread is on its way to its loop, a node of the main part
    /// that is not a loop runs not at all: the selection's merge, which
    /// [`Tx::close`] takes after the node.
    pub(super) fn unless_resuming(&mut self) -> Option<Id> {
        let way = self.ks.resume?.way?;
        let resuming = self.m.emit(op::LOAD, &Type::Bool, &[way.resuming]);
        let run = self.m.emit(op::LOGICAL_NOT, &Type::Bool, &[resuming]);
        Some(self.when(run))
    }

    pub(super) fn end_unless(&mut self, merge: Option<Id>) {
        if let Some(m) = merge {
            self.close(m);
        }
    }

    /// A loop of the main part, the `lo`th, holding the loops up to `hi`:
    /// while the thread is on its way, it is entered only when the
    /// thread's loop is one of these.
    pub(super) fn enter_on_way(&mut self, lo: u32, hi: u32) -> Option<Id> {
        let way = self.ks.resume?.way?;
        let b = Type::Bool;
        let resuming = self.m.emit(op::LOAD, &b, &[way.resuming]);
        let not = self.m.emit(op::LOGICAL_NOT, &b, &[resuming]);
        let target = self.m.emit(op::LOAD, &u32_type(), &[way.target]);
        let lo = self.m.constant_u32(lo);
        let hi = self.m.constant_u32(hi);
        let above = self.m.emit(op::U_GREATER_THAN_EQUAL, &b, &[target, lo]);
        let below = self.m.emit(op::U_LESS_THAN_EQUAL, &b, &[target, hi]);
        let inside = self.m.emit(op::LOGICAL_AND, &b, &[above, below]);
        let go = self.m.emit(op::LOGICAL_OR, &b, &[not, inside]);
        Some(self.when(go))
    }

    /// The words of a record that a thread saved in the `k`th loop needs:
    /// the word, whether it holds registers or uniform registers, and its
    /// low and high half. Of the registers these are the ones that the
    /// thread still reads (`live.rs`): every other half in the record would
    /// stay alive through every loop of the kernel (card #3206).
    fn record_halves(&self, k: u32) -> Vec<(u32, bool, [Option<u16>; 2])> {
        let live = self.ks.live[k as usize];
        let registers = (0..REG_HALVES / 2)
            .map(|w| {
                let halves = [2 * w as u16, 2 * w as u16 + 1];
                (w, true, halves.map(|h| live.has(h).then_some(h)))
            })
            .filter(|(_, _, halves)| halves.iter().any(Option::is_some));
        let uniforms = (0..self.iface.uniform_halves / 2).map(|w| {
            let halves = [2 * w as u16, 2 * w as u16 + 1];
            (REG_HALVES / 2 + w, false, halves.map(Some))
        });
        registers.chain(uniforms).collect()
    }

    /// At the start of each pass through the `k`th loop: the thread that
    /// saved itself in it takes its registers back and runs on.
    pub(super) fn resume_at(&mut self, k: u32) {
        let Some(r) = self.ks.resume else {
            return;
        };
        let Some(way) = r.way else {
            return;
        };
        let b = Type::Bool;
        let u = u32_type();
        let resuming = self.m.emit(op::LOAD, &b, &[way.resuming]);
        let target = self.m.emit(op::LOAD, &u, &[way.target]);
        let kc = self.m.constant_u32(k);
        let is = self.m.emit(op::I_EQUAL, &b, &[target, kc]);
        let here = self.m.emit(op::LOGICAL_AND, &b, &[resuming, is]);
        let merge = self.when(here);
        for (word, reg, halves) in self.record_halves(k) {
            let at = self.record_word(r, RECORD_HEADER_WORDS + word);
            let v = self.load_word(at);
            for (n, half) in halves.into_iter().enumerate() {
                let Some(half) = half else { continue };
                let n = self.m.constant_u32(16 * n as u32);
                let h = self.m.emit(op::SHIFT_RIGHT_LOGICAL, &u, &[v, n]);
                let h = self.m.emit(op::U_CONVERT, &u16_type(), &[h]);
                self.store_half(reg, half, h);
            }
        }
        let exec = self.exec.expect("a loop has the flag");
        let yes = self.m.constant_bool(true);
        self.m.emit_void(op::STORE, &[exec, yes]);
        let no = self.m.constant_bool(false);
        self.m.emit_void(op::STORE, &[way.resuming, no]);
        self.close(merge);
        self.known.clear();
    }

    /// The thread, active at the end of a pass through the `k`th loop and
    /// past its budget, writes its record and the status word's saved
    /// mark; the caller then stops it.
    pub(super) fn save_thread(&mut self, k: u32) {
        let r = self.ks.resume.expect("a kernel that saves");
        let u = u32_type();
        for (word, reg, halves) in self.record_halves(k) {
            let mut v = self.m.constant_u32(0);
            for (n, half) in halves.into_iter().enumerate() {
                let Some(half) = half else { continue };
                let n = self.m.constant_u32(16 * n as u32);
                let h = self.load_half(reg, half);
                let h = self.m.emit(op::U_CONVERT, &u, &[h]);
                let h = self.m.emit(op::SHIFT_LEFT_LOGICAL, &u, &[h, n]);
                v = self.m.emit(op::BITWISE_OR, &u, &[v, h]);
            }
            let at = self.record_word(r, RECORD_HEADER_WORDS + word);
            self.store_word(at, v);
        }
        let at = self.record_word(r, 1);
        let kc = self.m.constant_u32(k);
        self.store_word(at, kc);
        let at = self.record_word(r, 0);
        let saved = self.m.constant_u32(SAVED);
        self.store_word(at, saved);
        let status = self.push_word(PUSH_STATUS);
        let c0 = self.m.constant_u64(0);
        let named = self.m.emit(op::I_NOT_EQUAL, &Type::Bool, &[status, c0]);
        let merge = self.when(named);
        let off = self.m.constant_u64(STATUS_SAVED);
        let at = self.m.emit(op::I_ADD, &u64_type(), &[status, off]);
        let one = self.m.constant_u32(1);
        self.store_word(at, one);
        self.close(merge);
    }
}
