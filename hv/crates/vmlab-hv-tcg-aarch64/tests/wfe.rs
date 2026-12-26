//! `WFE` and its events (card #1607): the CPU waits while its event
//! register is clear, outside its run loop, and wakes for `SEV` and `SEVL`,
//! the end of its exclusive mark by another CPU's store, a line that is
//! high, and the event stream of the generic timer. A broadcast of a TLB
//! invalidation does not wait for a CPU in `WFE`.
//!
//! Sources: general knowledge of the event register and the wake-up events
//! of `WFE`. No file of S2 to S5, no QEMU source (X1), no Arm pseudocode
//! (X2).

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use vmlab_hv_tcg::{FlatMemory, SharedMemory};
use vmlab_hv_tcg_aarch64::shootdown::Shootdown;
use vmlab_hv_tcg_aarch64::sysreg::reg;
use vmlab_hv_tcg_aarch64::timer::Clock;
use vmlab_hv_tcg_aarch64::{Cpu, State, Stop};

const BASE: u64 = 0x4000_0000;
/// The code of the second CPU.
const OTHER: u64 = BASE + 0x100;
/// The lock word.
const DATA: u64 = BASE + 0x1000;

const NOP: u32 = 0xd503_201f;
const WFE: u32 = 0xd503_205f;
const SEV: u32 = 0xd503_209f;
const SEVL: u32 = 0xd503_20bf;
/// `B .`
const SPIN: u32 = 0x1400_0000;
/// `LDAXR w1, [x2]`
const LDAXR: u32 = 0x885f_fc41;
/// `CBZ w1, -8`: back to the `WFE` before the `LDAXR`.
const CBZ_BACK: u32 = 0x34ff_ffc1;
/// `STR w3, [x2]`
const STR: u32 = 0xb900_0043;
/// `LDXR w4, [x2]` ; `STXR w5, w3, [x2]` ; `CBNZ w5, -8`
const UNLOCK_EXCLUSIVE: [u32; 3] = [0x885f_7c44, 0x8805_7c43, 0x35ff_ffc5];
/// `TLBI VMALLE1IS` ; `DSB ISH`
const TLBI_ALL_IS: [u32; 2] = [0xd508_831f, 0xd503_3b9f];

/// The waiter: `SEVL ; WFE ; LDAXR w1, [x2] ; CBZ w1, back to WFE ; B .`,
/// the loop of a spinlock that waits with `WFE` for the lock word.
const WAITER: [u32; 5] = [SEVL, WFE, LDAXR, CBZ_BACK, SPIN];
/// Where the waiter ends once it saw the word set.
const WAITER_DONE: u64 = BASE + 16;

fn ram(words: &[(u64, &[u32])]) -> FlatMemory {
    let mut data = vec![0u8; 0x2000];
    for (at, code) in words {
        let at = (at - BASE) as usize;
        for (index, word) in code.iter().enumerate() {
            data[at + 4 * index..at + 4 * index + 4].copy_from_slice(&word.to_le_bytes());
        }
    }
    FlatMemory::new(BASE, data)
}

fn alone(words: &[u32]) -> Cpu<FlatMemory> {
    Cpu::new(ram(&[(BASE, words)]), State::reset(BASE))
}

/// Two CPUs of one machine on one RAM: the waiter at `BASE` and `other`
/// at `OTHER`, each with x2 at the lock word and x3 = 1.
fn pair(other: &[u32]) -> (Cpu<SharedMemory>, Cpu<SharedMemory>, Arc<Shootdown>) {
    let memory = SharedMemory::new(ram(&[(BASE, &WAITER), (OTHER, other)]));
    let shootdown = Arc::new(Shootdown::new(2));
    let make = |at: u64, id: usize| {
        let mut cpu = Cpu::new(memory.clone(), State::reset(at));
        cpu.shootdown = Some((shootdown.clone(), id));
        cpu.state.set_x(2, DATA);
        cpu.state.set_x(3, 1);
        cpu
    };
    (make(BASE, 0), make(OTHER, 1), shootdown)
}

#[test]
fn wfe_waits_while_the_event_register_is_clear() {
    for jit in [false, true] {
        let mut cpu = alone(&[WFE, NOP]);
        cpu.set_jit(jit).unwrap();
        assert_eq!(cpu.run(10), Stop::WaitEvent, "jit {jit}");
        // The PC is after the `WFE`, and nothing woke it.
        assert_eq!(cpu.state.pc(), BASE + 4);
        assert!(!cpu.take_event());
    }
}

#[test]
fn sevl_sets_the_register_of_its_own_cpu_and_one_wfe_clears_it() {
    for jit in [false, true] {
        let mut cpu = alone(&[SEVL, WFE, WFE, NOP]);
        cpu.set_jit(jit).unwrap();
        assert_eq!(cpu.run(10), Stop::WaitEvent, "jit {jit}");
        assert_eq!(cpu.state.pc(), BASE + 12, "the second WFE waits");
    }
}

#[test]
fn sev_sets_the_register_of_every_cpu_and_wakes_their_waits() {
    let (mut first, mut second, shootdown) = pair(&[SEV, WFE, SPIN]);
    let woken = Arc::new(AtomicU32::new(0));
    shootdown.set_wake(0, {
        let woken = woken.clone();
        Arc::new(move || {
            woken.fetch_add(1, Ordering::SeqCst);
        })
    });
    // The first CPU waits in its second `WFE` (the first takes `SEVL`)
    // with the lock word clear.
    assert_eq!(first.run(10), Stop::WaitEvent);
    assert_eq!(first.state.pc(), BASE + 8);
    assert!(!first.take_event());
    // The second sends an event, and its own `WFE` goes on too.
    assert_eq!(second.run(10), Stop::Budget);
    assert_eq!(second.state.pc(), OTHER + 8);
    assert_eq!(
        woken.load(Ordering::SeqCst),
        1,
        "the wait of the first was woken"
    );
    assert!(shootdown.has_event(0));
    assert!(first.take_event());
    assert!(!first.take_event(), "one event, taken once");
}

#[test]
fn a_line_that_is_high_wakes_wfe() {
    let mut cpu = alone(&[WFE, NOP, WFE, NOP]);
    // Masked or not, as for `WFI`.
    cpu.irq = true;
    assert_eq!(cpu.run(4), Stop::Budget);
    assert_eq!(cpu.state.pc(), BASE + 16);
    let mut cpu = alone(&[WFE, NOP]);
    cpu.fiq = true;
    assert_eq!(cpu.run(2), Stop::Budget);
    assert_eq!(cpu.state.pc(), BASE + 8);
}

#[test]
fn the_event_stream_of_the_timer_wakes_wfe_at_each_transition() {
    let mut cpu = alone(&[WFE, WFE, NOP]);
    cpu.clock = Clock::Manual(100);
    // EVNTEN, EVNTI 3: an event when bit 3 of the virtual counter goes from
    // 0 to 1, at 8 of every 16 counts.
    cpu.state.system.regs[reg::CNTKCTL_EL1] = 0x34;
    // The stream sent events before count 100, which the first `WFE`
    // takes. The second waits.
    assert_eq!(cpu.run(10), Stop::WaitEvent);
    assert_eq!(cpu.state.pc(), BASE + 8);
    assert_eq!(cpu.event_stream_deadline(), Some(104));
    cpu.clock = Clock::Manual(103);
    assert!(!cpu.take_event());
    cpu.clock = Clock::Manual(104);
    assert!(cpu.take_event());
    assert!(!cpu.take_event());
    assert_eq!(cpu.event_stream_deadline(), Some(120));
    // EVNTEN clear: no stream.
    cpu.state.system.regs[reg::CNTKCTL_EL1] = 0x30;
    cpu.clock = Clock::Manual(1000);
    assert!(!cpu.take_event());
    assert_eq!(cpu.event_stream_deadline(), None);
}

/// Phase macos-m1, card #2836 (S28): a waiter loads the lock word
/// exclusive and takes an exception before its `WFE`. Another CPU stores
/// to the word while the handler runs. The return from the handler ends
/// the mark that would have told the waiter of the store, and it sets the
/// event register, so the `WFE` after it goes on and the waiter sees the
/// new word. Without the event the waiter slept on a word that had
/// changed, until some interrupt.
#[test]
fn an_exception_return_sets_the_event_register_so_a_store_during_the_handler_is_not_lost() {
    /// `SVC #0` and `ERET`, and where the vector of a synchronous
    /// exception from the current level with SP_ELx is.
    const SVC: u32 = 0xd400_0001;
    const ERET: u32 = 0xd69f_03e0;
    const VECTORS: u64 = BASE + 0x400;
    const HANDLER: u64 = VECTORS + 0x200;
    for jit in [false, true] {
        let waiter = [LDAXR, SVC, WFE, LDAXR, SPIN];
        let memory = SharedMemory::new(ram(&[
            (BASE, &waiter),
            (OTHER, &[STR, SPIN]),
            (HANDLER, &[NOP, ERET]),
        ]));
        let shootdown = Arc::new(Shootdown::new(2));
        let make = |at: u64, id: usize| {
            let mut cpu = Cpu::new(memory.clone(), State::reset(at));
            cpu.shootdown = Some((shootdown.clone(), id));
            cpu.state.system.regs[reg::VBAR_EL1] = VECTORS;
            cpu.state.set_x(2, DATA);
            cpu.state.set_x(3, 1);
            cpu.set_jit(jit).unwrap();
            cpu
        };
        let (mut first, mut second) = (make(BASE, 0), make(OTHER, 1));
        // The load, with the word clear, and the exception.
        for _ in 0..3 {
            assert_eq!(first.run(1), Stop::Budget, "jit {jit}");
        }
        assert_eq!(first.state.pc(), HANDLER + 4, "jit {jit}: in the handler");
        assert_eq!(first.state.x(1), 0);
        assert!(first.holds_mark());
        // The store of the other CPU, while the handler runs.
        assert_eq!(second.run(1), Stop::Budget);
        // The return, the `WFE` and the second load: no wait.
        assert_eq!(
            first.run(8),
            Stop::Budget,
            "jit {jit}: the WFE does not wait"
        );
        assert_eq!(first.state.pc(), BASE + 16, "jit {jit}");
        assert_eq!(first.state.x(1), 1, "jit {jit}: the waiter saw the store");
    }
    // One event: a second `WFE` after the return waits.
    let memory = ram(&[(BASE, &[SVC, WFE, WFE, NOP]), (HANDLER, &[ERET])]);
    let mut cpu = Cpu::new(memory, State::reset(BASE));
    cpu.state.system.regs[reg::VBAR_EL1] = VECTORS;
    assert_eq!(cpu.run(10), Stop::WaitEvent);
    assert_eq!(cpu.state.pc(), BASE + 12, "the second WFE waits");
}

#[test]
fn a_store_of_another_cpu_ends_the_mark_and_wakes_the_waiter_once() {
    for jit in [false, true] {
        let (mut first, mut second, _shootdown) = pair(&[STR, SPIN]);
        first.set_jit(jit).unwrap();
        second.set_jit(jit).unwrap();
        // The waiter loaded the word with its mark and waits.
        assert_eq!(first.run(10), Stop::WaitEvent, "jit {jit}");
        assert!(first.holds_mark());
        assert!(!first.take_event());
        // The other CPU's plain store ends the mark: one event.
        assert_eq!(second.run(2), Stop::Budget);
        assert!(first.take_event(), "jit {jit}");
        assert!(!first.holds_mark());
        assert!(!first.take_event());
        // The waiter loads the word again and leaves its loop.
        assert_eq!(first.run(10), Stop::Budget);
        assert_eq!(first.state.pc(), WAITER_DONE);
        assert_eq!(first.state.x(1), 1);
    }
}

/// The two CPUs on two threads: the waiter sleeps in its `WFE` until the
/// other CPU's exclusive store sets the word, which wakes its sleep
/// through the mailbox. Nothing else wakes it: without that wake the test
/// does not end.
#[test]
fn an_exclusive_store_of_another_cpu_wakes_a_cpu_that_sleeps_in_wfe() {
    for jit in [false, true] {
        let (mut first, mut second, shootdown) = pair(&UNLOCK_EXCLUSIVE);
        first.set_jit(jit).unwrap();
        second.set_jit(jit).unwrap();
        let (asleep, sleeping) = std::sync::mpsc::channel();
        let waiter = std::thread::spawn({
            let shootdown = shootdown.clone();
            move || {
                let thread = std::thread::current();
                shootdown.set_wake(0, Arc::new(move || thread.unpark()));
                let mut waits = 0;
                loop {
                    match first.run(1000) {
                        Stop::WaitEvent => {
                            waits += 1;
                            first.watch_mark(true);
                            let _ = asleep.send(());
                            while !first.take_event() {
                                std::thread::park();
                            }
                            first.watch_mark(false);
                        }
                        Stop::Budget if first.state.pc() == WAITER_DONE => break,
                        Stop::Budget => {}
                        stop => panic!("the waiter stopped: {stop:?}"),
                    }
                }
                (first.state.x(1), waits)
            }
        });
        sleeping.recv().unwrap();
        // The unlock: an exclusive store of 1.
        assert_eq!(second.run(3), Stop::Budget);
        assert_eq!(second.state.x(5), 0, "the exclusive store wrote");
        let (word, waits) = waiter.join().unwrap();
        assert_eq!(word, 1, "jit {jit}");
        assert!(waits >= 1);
    }
}

/// Card #3217: an atomic of compiled code wakes the CPUs that wait in `WFE`
/// with a mark, as one of the thunk does, and calls nothing while none waits.
#[test]
fn an_inline_atomic_wakes_the_cpus_that_wait_with_a_mark() {
    // `LDADD x3, x4, [x2]`, `B .`
    const LDADD: u32 = 0xf823_0044;
    let shootdown = Arc::new(Shootdown::new(2));
    let mut waiter = alone(&[NOP]);
    waiter.shootdown = Some((shootdown.clone(), 0));
    let state = State::reset_as(BASE, &vmlab_hv_tcg_aarch64::sysreg::V8_5);
    let mut cpu = Cpu::new(ram(&[(BASE, &[LDADD, LDADD, LDADD, SPIN])]), state);
    cpu.set_jit(true).unwrap();
    cpu.shootdown = Some((shootdown.clone(), 1));
    cpu.state.set_x(2, DATA);
    cpu.state.set_x(3, 1);
    let woken = Arc::new(AtomicU32::new(0));
    shootdown.set_wake(0, {
        let woken = woken.clone();
        Arc::new(move || {
            woken.fetch_add(1, Ordering::SeqCst);
        })
    });
    for (waits, wakes) in [(false, 0), (true, 3), (false, 3)] {
        waiter.watch_mark(waits);
        cpu.state.set_pc(BASE);
        assert_eq!(cpu.run(3), Stop::Budget);
        assert_eq!(woken.load(Ordering::SeqCst), wakes, "waits: {waits}");
    }
    assert_eq!(cpu.state.x(4), 8);
    // Only the first of the nine ran in the thunk.
    assert_eq!(cpu.jit_counts().machine.atomics, 1);
}

/// A CPU that waits in `WFE` is outside its run loop: a `TLBI ... IS` of
/// another CPU finds no CPU to wait for. Were the waiter counted as
/// running, the broadcast would wait for it to take its mail, which it
/// never does here, and the test would not end.
#[test]
fn a_tlbi_broadcast_does_not_wait_for_a_cpu_in_wfe() {
    for jit in [false, true] {
        let (mut first, mut second, _shootdown) = pair(&[TLBI_ALL_IS[0], TLBI_ALL_IS[1], SPIN]);
        first.set_jit(jit).unwrap();
        second.set_jit(jit).unwrap();
        assert_eq!(first.run(10), Stop::WaitEvent);
        assert_eq!(second.run(3), Stop::Budget);
        let waits = second.jit_counts().machine.waits.all;
        assert_eq!((waits.count, waits.waited), (1, 0), "jit {jit}");
        // The waiter takes the invalidation when it runs again, and waits
        // again: the word is still clear.
        assert_eq!(first.run(10), Stop::WaitEvent);
        assert_eq!(first.state.pc(), BASE + 8);
    }
}
