//! What one CPU of a machine must tell the others (card C13, 3e card J7).
//!
//! The `TLBI` operations of the Inner Shareable domain (`VMALLE1IS`,
//! `VAE1IS`, `ASIDE1IS` and the rest) invalidate the TLB of every CPU, not
//! only of the one that runs them. A page that gets translated code loses
//! its write entries in the fast TLB of every CPU before its code is read
//! (3e DESIGN.md H11c). A store into a page that holds translated code of
//! some CPU tells every other CPU to look at its blocks again before it runs
//! one (H11a).
//!
//! Each CPU has a mailbox. The CPU that posts applies the invalidation to
//! itself, posts it to every other mailbox, kicks every other CPU through
//! its seat (H10c), so that a CPU in compiled code leaves it at its next
//! block head, and then waits until each other CPU that is inside its run
//! loop has taken its mail. A CPU takes its mail before every block that the
//! loop starts. A waiter kicks again while it waits: a
//! kick can be lost (`vmlab_hv_tcg_jit::seat`). A CPU outside its run loop
//! (halted, paused, or not started) holds no translation that it uses, and
//! takes its mail when it runs again. So when the operation completes, no
//! other CPU translates through what it invalidated, which is what the guest
//! counts on after the `DSB ISH` that follows it.
//!
//! A CPU inside a device access of a block leaves its run loop for that
//! time (3e card T3-D4): a device can take seconds on a loaded host, and
//! every other CPU that posted waited that long. It holds no translation
//! that it uses while the device runs, and it takes its mail when the
//! device returns, before the block goes on (`Away`).
//!
//! A CPU that waits for the others to take its post leaves its run loop too
//! (macos-m1 card #3672, `Shootdown::while_away`). It ran no guest code while
//! it waited, but the others waited until it took their mail, and one that
//! the host gave no CPU took none. Two CPUs that post at the same time so do
//! not wait on each other either.
//!
//! The mailbox also holds what the events of `SEV` and `WFE` need across
//! CPUs (card #1607): the event register as another CPU's `SEV` sets it,
//! whether the CPU waits in `WFE` with an exclusive mark, and what wakes
//! its owner's wait. A CPU that waits in `WFE` is outside its run loop, as
//! one in `WFI`, so a broadcast does not wait for it.
//!
//! The rule is general knowledge of the architecture: a TLB maintenance
//! operation of the Inner Shareable domain affects every PE of that domain.
//! No file of S2 to S5 was opened, no QEMU source (X1) and no Arm pseudocode
//! (X2).

use crate::mmu::Regime;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering, fence};
use std::sync::{Arc, Mutex};
use vmlab_hv_tcg_jit::seat::Seat;

/// One TLB invalidation of a regime, as each CPU applies it: EL1&0, or
/// EL2&0 on a model with EL2 (E6 of phase asahi).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Invalidation {
    /// Every entry of every regime (`VMALLE1`, `ALLE2`, `ALLE1`).
    All,
    /// The entries of one address, of one ASID or of every ASID (`VAE1`,
    /// `VALE1`, `VAAE1`, `VAALE1`, `VAE2`, `VALE2`). `argument` is the
    /// register of the operation, as the TLB reads it.
    Page {
        argument: u64,
        asid: Option<u16>,
        regime: Regime,
    },
    /// The entries of one ASID (`ASIDE1`).
    Asid(u16, Regime),
    /// The entries of a range of addresses, of one ASID or of every ASID
    /// (`RVAE1`, `RVALE1`, `RVAAE1`, `RVAALE1`, N11 of phase-aarch64-v8x,
    /// and `RVAE2`, `RVALE2`). `argument` is the register of the operation
    /// (`mmu::range_of`).
    Range {
        argument: u64,
        asid: Option<u16>,
        regime: Regime,
    },
    /// Every entry of one regime: the forms of `TLBI` by IPA, which reach
    /// the entries of EL1&0 that stage 2 made (E9 of phase asahi).
    Regime(Regime),
    /// The write entries of the fast TLB for the physical page at this
    /// address: another CPU translates code there (H11c).
    CodePage(u64),
}

/// What a CPU takes from its mailbox.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Mail {
    pub invalidations: Vec<Invalidation>,
    /// Another CPU stored into a page that holds translated code: the
    /// blocks are looked at again before the next one runs.
    pub code: bool,
}

/// Each mailbox on cache lines of its own: a CPU reads `pending` before
/// every block, and another CPU writes its own `running` at every run
/// (3e card T3-D4).
#[derive(Default)]
#[repr(align(128))]
struct Mailbox {
    /// There is mail. Read before every block, so it is one load.
    pending: AtomicBool,
    /// The CPU is inside its run loop and translates.
    running: AtomicBool,
    mail: Mutex<Mail>,
    /// The seat of the compiled code of the CPU, which a post kicks.
    seat: Mutex<Option<Arc<Seat>>>,
    /// The event register of the CPU as another CPU's `SEV` set it (card
    /// #1607). The CPU's own `SEVL` and the other sources it sees itself.
    event: AtomicBool,
    /// The CPU waits in `WFE` with an exclusive mark: an exclusive store or
    /// an atomic of another CPU wakes its owner, which looks at the mark.
    watching: AtomicBool,
    /// What wakes the owner of the CPU while it waits outside the loop.
    wake: Mutex<Option<Wake>>,
}

/// What a machine gives the mailbox of a CPU to wake its wait in `WFE`.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// The mailboxes of the CPUs of one machine.
pub struct Shootdown {
    cpus: Vec<Mailbox>,
    /// How many CPUs wait in `WFE` with an exclusive mark (`watching`): a
    /// store asks one load of this before it looks for them.
    watchers: AtomicUsize,
}

/// The most invalidations that a mailbox keeps one by one. More become one
/// invalidation of every entry, which drops the fast TLB whole too.
const MAIL: usize = 64;

impl Shootdown {
    pub fn new(cpus: usize) -> Self {
        Self {
            cpus: (0..cpus).map(|_| Mailbox::default()).collect(),
            watchers: AtomicUsize::new(0),
        }
    }

    pub fn cpus(&self) -> usize {
        self.cpus.len()
    }

    /// Post `invalidation` to every CPU but `from`, and kick them.
    pub(crate) fn post(&self, from: usize, invalidation: Invalidation) {
        self.post_with(from, |mail| {
            let invalidations = &mut mail.invalidations;
            if invalidations.len() >= MAIL || invalidations.last() == Some(&Invalidation::All) {
                invalidations.clear();
                invalidations.push(Invalidation::All);
            } else {
                invalidations.push(invalidation);
            }
        });
    }

    /// Tell every CPU but `from` that a page of translated code was
    /// written, and kick them.
    pub(crate) fn post_code(&self, from: usize) {
        self.post_with(from, |mail| mail.code = true);
    }

    fn post_with(&self, from: usize, add: impl Fn(&mut Mail)) {
        for (id, mailbox) in self.cpus.iter().enumerate() {
            if id == from {
                continue;
            }
            {
                let mut mail = mailbox.mail.lock().unwrap_or_else(|e| e.into_inner());
                add(&mut mail);
                mailbox.pending.store(true, Ordering::SeqCst);
            }
            Self::kick(mailbox);
        }
    }

    fn kick(mailbox: &Mailbox) {
        if let Some(seat) = &*mailbox.seat.lock().unwrap_or_else(|e| e.into_inner()) {
            seat.kick();
        }
    }

    /// Kick again every CPU but `from` that runs and has not taken its
    /// mail: a kick can be lost.
    pub(crate) fn kick_outstanding(&self, from: usize) {
        for (id, mailbox) in self.cpus.iter().enumerate() {
            if id != from
                && mailbox.running.load(Ordering::SeqCst)
                && mailbox.pending.load(Ordering::Acquire)
            {
                Self::kick(mailbox);
            }
        }
    }

    /// The mail of `cpu`, when it has some.
    pub(crate) fn take(&self, cpu: usize) -> Option<Mail> {
        let mailbox = &self.cpus[cpu];
        if !mailbox.pending.load(Ordering::Acquire) {
            return None;
        }
        let mut mail = mailbox.mail.lock().unwrap_or_else(|e| e.into_inner());
        mailbox.pending.store(false, Ordering::Release);
        Some(std::mem::take(&mut *mail))
    }

    /// Whether `cpu` has mail that it has not taken.
    #[cfg(test)]
    pub(crate) fn has_mail(&self, cpu: usize) -> bool {
        self.cpus[cpu].pending.load(Ordering::Acquire)
    }

    /// Whether `cpu` is in its run loop.
    #[cfg(test)]
    pub(crate) fn is_running(&self, cpu: usize) -> bool {
        self.cpus[cpu].running.load(Ordering::SeqCst)
    }

    /// Whether some CPU but `from` that runs has mail that it has not taken.
    /// The post stored `pending` before, and a CPU that enters its loop
    /// stores `running` before it looks at `pending`: one of the two sees
    /// the other (both sequentially consistent).
    pub(crate) fn outstanding(&self, from: usize) -> bool {
        self.cpus.iter().enumerate().any(|(id, mailbox)| {
            id != from
                && mailbox.running.load(Ordering::SeqCst)
                && mailbox.pending.load(Ordering::Acquire)
        })
    }

    /// Run `wait`, in which `cpu` runs no guest code and uses no
    /// translation, with the CPU out of its run loop: no other CPU waits for
    /// it. The caller takes the mail after this, before anything else.
    pub(crate) fn while_away(&self, cpu: usize, wait: impl FnOnce()) {
        let was = self.leave(cpu);
        wait();
        if was {
            self.enter(cpu);
        }
    }

    /// `cpu` leaves its run loop for a device access or a wait, and says
    /// whether it was in it.
    fn leave(&self, cpu: usize) -> bool {
        self.cpus[cpu].running.swap(false, Ordering::SeqCst)
    }

    /// `cpu` comes back from a device access or a wait. Its mail is looked at
    /// after this.
    fn enter(&self, cpu: usize) {
        self.cpus[cpu].running.store(true, Ordering::SeqCst);
        fence(Ordering::SeqCst);
    }

    /// `cpu` enters or leaves its run loop. A CPU that enters has mail
    /// posted before it is in the loop taken by its first block.
    pub(crate) fn set_running(&self, cpu: usize, running: bool) {
        self.cpus[cpu].running.store(running, Ordering::SeqCst);
    }

    /// The seat that the compiled code of `cpu` runs on, which a post
    /// kicks.
    pub(crate) fn seat(&self, cpu: usize, seat: &Arc<Seat>) {
        let mut place = self.cpus[cpu]
            .seat
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if !place.as_ref().is_some_and(|now| Arc::ptr_eq(now, seat)) {
            *place = Some(seat.clone());
        }
    }
}

impl Shootdown {
    /// `SEV` of `from`: set the event register of every other CPU and wake
    /// those that wait (card #1607).
    pub(crate) fn send_event(&self, from: usize) {
        for (id, mailbox) in self.cpus.iter().enumerate() {
            if id != from {
                mailbox.event.store(true, Ordering::SeqCst);
                Self::wake(mailbox);
            }
        }
    }

    /// Take the event that another CPU sent `cpu`: whether there was one.
    pub(crate) fn take_event(&self, cpu: usize) -> bool {
        let event = &self.cpus[cpu].event;
        event.load(Ordering::Relaxed) && event.swap(false, Ordering::SeqCst)
    }

    /// Whether another CPU sent `cpu` an event that it has not taken.
    pub fn has_event(&self, cpu: usize) -> bool {
        self.cpus[cpu].event.load(Ordering::SeqCst)
    }

    /// What wakes the wait of `cpu` in `WFE`: the machine's waker of it.
    pub fn set_wake(&self, cpu: usize, wake: Wake) {
        *self.cpus[cpu]
            .wake
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(wake);
    }

    /// `cpu` starts (`on`) or ends a wait in `WFE` with an exclusive mark.
    pub(crate) fn watch(&self, cpu: usize, on: bool) {
        let mailbox = &self.cpus[cpu];
        if mailbox.watching.swap(on, Ordering::SeqCst) != on {
            if on {
                self.watchers.fetch_add(1, Ordering::SeqCst);
            } else {
                self.watchers.fetch_sub(1, Ordering::SeqCst);
            }
        }
        // The waiter looks at its mark after this: a store before it is
        // seen there, a store after it sees the waiter.
        fence(Ordering::SeqCst);
    }

    /// The count of the CPUs that wait in `WFE` with an exclusive mark, which
    /// compiled code reads after an atomic of its own (`jit::Context::waiters`):
    /// its locked instruction is the fence that `nudge` runs before its look.
    pub(crate) fn waiters(&self) -> &AtomicUsize {
        &self.watchers
    }

    /// `from` stored where another CPU can hold its mark: wake each CPU
    /// that waits in `WFE` with one, which looks whether its mark is gone.
    #[inline]
    pub(crate) fn nudge(&self, from: usize) {
        fence(Ordering::SeqCst);
        if self.watchers.load(Ordering::SeqCst) == 0 {
            return;
        }
        for (id, mailbox) in self.cpus.iter().enumerate() {
            if id != from && mailbox.watching.load(Ordering::SeqCst) {
                Self::wake(mailbox);
            }
        }
    }

    fn wake(mailbox: &Mailbox) {
        let wake = mailbox
            .wake
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(wake) = wake {
            wake();
        }
    }
}

/// The `Quiesce` of a CPU of a machine, for one device access of a block
/// (3e card T3-D4). After the access, the CPU takes its mail when `left`
/// says that it left its loop.
pub(crate) struct Away<'a> {
    shootdown: &'a Shootdown,
    cpu: usize,
    /// The CPU was in its run loop when it left: it goes back into it.
    was: bool,
    pub(crate) left: bool,
}

impl<'a> Away<'a> {
    pub(crate) fn new(shootdown: &'a Shootdown, cpu: usize) -> Self {
        Self {
            shootdown,
            cpu,
            was: false,
            left: false,
        }
    }
}

impl vmlab_hv_tcg::Quiesce for Away<'_> {
    fn leave(&mut self) {
        self.was = self.shootdown.leave(self.cpu);
        self.left = true;
    }

    fn enter(&mut self) {
        if self.was {
            self.shootdown.enter(self.cpu);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mail(invalidations: Vec<Invalidation>) -> Mail {
        Mail {
            invalidations,
            code: false,
        }
    }

    #[test]
    fn a_post_kicks_the_seat_of_every_other_cpu_and_code_mail_is_a_flag() {
        let shootdown = Shootdown::new(2);
        let seat = Arc::new(Seat::new());
        shootdown.seat(1, &seat);
        // SAFETY: the seat lives, and no code runs on it.
        unsafe {
            (*seat.context()).budget = 100;
        }
        shootdown.post_code(0);
        shootdown.post_code(0);
        // SAFETY: as above.
        unsafe {
            assert!(vmlab_hv_tcg_jit::seat::kicked(seat.context()));
            assert_eq!(vmlab_hv_tcg_jit::seat::left(seat.context()), 100);
        }
        assert_eq!(
            shootdown.take(1),
            Some(Mail {
                invalidations: Vec::new(),
                code: true
            })
        );
        assert_eq!(shootdown.take(0), None);
    }

    #[test]
    fn mail_goes_to_every_other_cpu_once() {
        let shootdown = Shootdown::new(3);
        shootdown.post(1, Invalidation::Asid(7, Regime::El10));
        assert_eq!(
            shootdown.take(0),
            Some(mail(vec![Invalidation::Asid(7, Regime::El10)]))
        );
        assert_eq!(shootdown.take(0), None);
        assert_eq!(shootdown.take(1), None);
        assert_eq!(
            shootdown.take(2),
            Some(mail(vec![Invalidation::Asid(7, Regime::El10)]))
        );
    }

    #[test]
    fn a_full_mailbox_becomes_one_invalidation_of_everything() {
        let shootdown = Shootdown::new(2);
        for page in 0..(MAIL as u64 + 5) {
            shootdown.post(
                0,
                Invalidation::Page {
                    argument: page,
                    asid: None,
                    regime: Regime::El10,
                },
            );
        }
        assert_eq!(shootdown.take(1), Some(mail(vec![Invalidation::All])));
    }

    #[test]
    fn a_cpu_away_in_a_device_is_not_waited_for_and_comes_back_as_it_left() {
        use vmlab_hv_tcg::Quiesce;
        let shootdown = Shootdown::new(2);
        shootdown.set_running(1, true);
        let mut away = Away::new(&shootdown, 1);
        away.leave();
        shootdown.post(0, Invalidation::All);
        assert!(!shootdown.outstanding(0));
        away.enter();
        assert!(away.left);
        assert!(shootdown.outstanding(0));
        shootdown.take(1);
        // A CPU outside its loop (a step of the debug port) stays outside.
        shootdown.set_running(1, false);
        let mut away = Away::new(&shootdown, 1);
        away.leave();
        away.enter();
        shootdown.post(0, Invalidation::All);
        assert!(!shootdown.outstanding(0));
    }

    #[test]
    fn an_event_reaches_every_other_cpu_once_and_wakes_its_wait() {
        use std::sync::atomic::AtomicU32;
        let shootdown = Shootdown::new(3);
        let woken: Arc<[AtomicU32; 3]> = Arc::new(Default::default());
        for cpu in 0..3 {
            let woken = woken.clone();
            shootdown.set_wake(
                cpu,
                Arc::new(move || {
                    woken[cpu].fetch_add(1, Ordering::SeqCst);
                }),
            );
        }
        shootdown.send_event(1);
        assert!(shootdown.has_event(0) && shootdown.has_event(2));
        assert!(!shootdown.has_event(1));
        let counts = |woken: &[AtomicU32; 3]| woken.each_ref().map(|n| n.load(Ordering::SeqCst));
        assert_eq!(counts(&woken), [1, 0, 1]);
        assert!(shootdown.take_event(0));
        assert!(!shootdown.take_event(0));
        assert!(!shootdown.take_event(1));
        // A store wakes only a CPU that waits with a mark, and not the CPU
        // that stored.
        shootdown.nudge(1);
        assert_eq!(counts(&woken), [1, 0, 1]);
        shootdown.watch(2, true);
        shootdown.watch(2, true);
        shootdown.nudge(1);
        shootdown.nudge(2);
        assert_eq!(counts(&woken), [1, 0, 2]);
        shootdown.watch(2, false);
        shootdown.nudge(1);
        assert_eq!(counts(&woken), [1, 0, 2]);
        assert_eq!(shootdown.watchers.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn only_a_running_cpu_with_mail_is_waited_for() {
        let shootdown = Shootdown::new(2);
        shootdown.post(0, Invalidation::All);
        assert!(!shootdown.outstanding(0));
        shootdown.set_running(1, true);
        assert!(shootdown.outstanding(0));
        shootdown.take(1);
        assert!(!shootdown.outstanding(0));
    }
}
