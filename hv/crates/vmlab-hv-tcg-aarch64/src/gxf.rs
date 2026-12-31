//! SPRR and GXF of the Apple cores (phase asahi N21, N22, card Z18), on a
//! CPU model with `Extensions::GXF`.
//!
//! - **SPRR.** With the enable bit of `SPRR_CONFIG_EL1` set, the four
//!   permission bits of a leaf descriptor, AP[2], AP[1], UXN and PXN as the
//!   bits 3 to 0, are an index into a permission register of sixteen fields
//!   of four bits. A field gives the rights at the normal level in its bits
//!   1 and 0 and at the guarded level in its bits 3 and 2 ([`EL_RIGHTS`],
//!   [`GL_RIGHTS`], the table of W1). EL0 has a register of its own, and
//!   so do EL1 and, on this model with EL2, EL2 and the EL0 of the regime
//!   EL2&0. The walk takes the rights from the registers in place of the
//!   fixed function (`mmu::walk`), and the TLB drops its entries when the
//!   registers or the enable bit change (`mmu::Controls::sprr`). It keeps
//!   entries of their own for the guarded state and for the normal one
//!   (`mmu::Mmu::sync`, card #2916). The bits of the tables on the way do
//!   not go into the index ("The tables" below). WXN does not act while
//!   SPRR is on.
//! - **GXF.** Two lateral levels, GL1 beside EL1 and GL2 beside EL2, with
//!   the same translation tables and the rights of SPRR's guarded half.
//!   `genter` enters the guarded level of the current level at its entry
//!   register and saves where it came from in the guarded level's bank:
//!   ELR the next instruction, SPSR the PSTATE, ASPSR 0 (from the normal
//!   level), and the immediate of the instruction in ESR. `gexit` returns
//!   to ELR with the PSTATE of SPSR, to the guarded level where ASPSR has
//!   its bit 0, else to the normal one. A guarded level has its own stack
//!   pointer, vector base, saved PSTATE, syndrome, fault address, return
//!   address, thread pointer, entry and abort entry. An exception taken
//!   from a guarded level to its own level stays guarded and goes through
//!   the guarded bank: VBAR_GL plus the usual offset, ASPSR 1.
//!   An `ERET` while guarded returns through the guarded bank too, to ELR
//!   with the PSTATE of SPSR, and stays guarded whatever ASPSR holds
//!   ("The return while guarded" below).
//!   `GXF_STATUS_EL1` bit 0 says that the CPU is guarded. `at_as1elx`
//!   translates the address of its register in the current regime and
//!   leaves what `PAR_EL1` would hold there.
//! - **The names.** The `_EL1` and `_GL1` names reach the registers of the
//!   current level: of EL1 and GL1 at EL1, of EL2 and GL2 at EL2, as the
//!   names of EL1 reach those of EL2 under E2H. The `_EL12`, `_EL02` and
//!   `_GL12` names reach those of EL1 and GL1 from EL2 and are undefined at
//!   EL1. Every name but one is undefined at EL0 (see "EL0" below). The permission registers and a
//!   write of `GXF_CONFIG_EL1` need SPRR on, and the registers of the
//!   guarded levels need GXF on; `SPRR_CONFIG_EL1`, a read of
//!   `GXF_CONFIG_EL1` and `GXF_STATUS_EL1` need neither, as the page of the
//!   register dumps reads them on a core with both off.
//! - **The `_GL2` names.** m1n1's list of Apple registers names a bank of
//!   GL2 of its own beside the `_GL1` names, at CRm 11 of the same group.
//!   One of them is here, `TPIDR_GL2`, the one that a guest writes: the
//!   kernel of macOS 13.5 at EL2, guarded, with a kernel address (phase
//!   macos-m1, card MC6e). It reaches the thread pointer of GL2 at EL2 and
//!   is undefined at EL1 and EL0, as a name of EL2 is, and needs GXF on as
//!   the rest of the bank does.
//! - **EL0.** While SPRR is on, a program at EL0 reads and writes
//!   `SPRR_PERM_EL0`, the permission register of its own level: of the
//!   EL0 of the regime EL2&0 while `HCR_EL2.TGE` is set, else of the EL0
//!   of EL1&0. Every other name, and this one with SPRR off, is undefined
//!   there. The texts: W3 runs a test program that writes and reads the
//!   register "from a regular userspace program running on the M1", and
//!   says that the system's function for the pages of a JIT writes it
//!   with a value of the page that the kernel shares with every program.
//!   The guest that needs it (phase macos-m1, card #2780, stop Y10, mark
//!   TR): the loader of the first program of macOS 13.5 reads the
//!   register at EL0 and writes it back with one field changed from
//!   read-only to read-write, before its allocator stores a word; the
//!   published loader names that step (dyld, `lsl/Allocator.h`,
//!   `makeWriteable`, under the kernel's `dyld_hw_tpro`). With the name
//!   undefined the first program died there. A write from EL0 is held
//!   by the lock bit of the EL0 permissions as one from the normal level
//!   is ("The locks" below): with the bit set it changes the bits that
//!   the mask register of the EL0 permissions opens ("The masks" below)
//!   and no other. W3 found "almost all bits are locked to their initial
//!   value".
//! - **The locks.** A lock bit of `SPRR_CONFIG_EL1` stops a write from the
//!   normal level and not one from the guarded level. The kernel of macOS
//!   13.5 shows the half that matters (phase macos-m1, card MC6f): it sets
//!   the bits 1, 4 and 5 from EL2, later writes `SPRR_PERM_EL1` in GL2, and
//!   its PPL entry reads the register there and refuses the call when the
//!   value is not the one written. That the guarded level also writes past
//!   the lock of the configuration is ours (D).
//!   A lock of the permissions does not hold every bit against the
//!   normal level: its mask register says which bits a write still
//!   changes ("The masks" below).
//! - **The masks.** m1n1's list names two more registers,
//!   `SPRR_UMPRR_EL1` and `SPRR_PMPRR_EL1`, and no open text gives their
//!   rule. Here each is the mask of a permission register, the first of
//!   the EL0 permissions and the second of the privileged ones, with two
//!   bits for each of the sixteen indexes: the bit `2 * i + b` of the
//!   mask opens the bit `4 * i + b` of the permission register, `b` 0 or
//!   1, which are the two bits of a field that the normal level's rights
//!   differ by ([`open`]). Under a lock bit a write from the normal
//!   level, or from EL0, changes the open bits and no other. Without the
//!   lock bit, and from the guarded level, a write changes every bit, as
//!   before. The rule is read from the kernel of macOS 13.5 (phase
//!   macos-m1, cards #2780 and #2784, mark TR). That kernel sets the lock
//!   bits 1, 4 and 5 and then needs two kinds of write from EL2, not
//!   guarded, to take, both in the field of the index 9, which the
//!   published pmap calls the XO index that TPRO mappings use
//!   (`osfmk/arm/pmap/pmap.c`). One: when a thread that made that field
//!   of `SPRR_PERM_EL0` read-write at EL0 comes back from a wait, the
//!   guarded code has written the register with the field read-only, and
//!   the kernel writes the thread's value back. Two: around a copy into
//!   such a page of a program the kernel writes its own register with
//!   that field read-write and then read-only again. With every locked
//!   write dropped the thread's next store took a permission fault and
//!   the copy failed with a bad address for ever. The kernel writes the
//!   mask of the EL0 permissions from its guarded code at each change of
//!   thread, with one bit of the pair of the index 9 or with 0, and the
//!   mask of its own permissions a few times from EL2, with the same one
//!   bit. In one boot of 60 s each of 26,032 locked writes that changed a
//!   permission register changed one bit, the one that this rule gives
//!   from the mask of the moment (#2784, the report's MC7b). A rule that
//!   opens the whole field for a mask bit fits the same writes and is
//!   wider than needed. The first form of the model had the open fields
//!   as two constants fitted to the same trace (#2780, D2), the fields 5
//!   and 9. The field 5 was W3's JIT field, which no mask of this kernel
//!   opens, so a write of it under the lock is now dropped (D). Ours (D):
//!   the names reach the masks of the current level as the permission
//!   names do, EL2's at EL2 and EL1's at EL1, with no name from EL2 for
//!   those of EL1. They are stored with SPRR off, since the kernel reads
//!   the first before it turns SPRR on. Every level but EL0 writes them
//!   under every lock bit, so here a lock does not hold a kernel that
//!   writes the mask first; whether the chip locks the masks no open text
//!   says, and the 13.5 kernel writes the second one from EL2, not
//!   guarded, after it set the lock bits.
//! - **The tables.** The index is made of the four bits of the leaf alone:
//!   PXNTable, UXNTable and APTable of the tables on the way change nothing.
//!   macOS 27.3.1 shows it for PXNTable (phase macos-m1, card #3688, stop
//!   G1561, mark TR). It maps one region of 1599 pages through a table with
//!   that bit, and the other pages that it gives to its guarded EL0 through
//!   tables without it. A page given to the guarded EL0 has the index 4,
//!   which that EL0 reads and writes. This model had the bit of the table
//!   in the index before, so a page of the region had the index 5, which
//!   opens nothing, and the first write of the page ended the guest: in six
//!   boots of about 200, since the guest seldom gives a page of the region.
//!   For UXNTable the published pmap shows it (`osfmk/arm/pmap/pmap.c`,
//!   `osfmk/arm64/arm_vm_init.c`): the kernel's memory lies under tables
//!   with both bits, and there single leaves change between a page that the
//!   kernel writes and one that only the protected layer writes, which are
//!   the indexes 3 and 1 in the kernel of 13.5 (mark TR). For the two bits
//!   of APTable it is ours (D), by the same rule.
//! - **The return while guarded.** An `ERET` that runs at a guarded level
//!   returns to ELR of the guarded bank with the PSTATE of its SPSR, and
//!   the level stays guarded: ASPSR is not read. The kernel of macOS 13.5
//!   shows it (phase macos-m1, card #2723, MC6i): an interrupt is taken
//!   while its guarded code runs, the kernel serves it at the normal level
//!   and enters the guarded level again with `genter`, and there the
//!   guarded code writes `ELR_GL1` with the interrupted address and
//!   `SPSR_GL1` with the interrupted PSTATE, leaves `ASPSR_GL1` at the 0
//!   of the `genter`, and runs `ERET`. The interrupted code is guarded
//!   code, so the return has to stay guarded. Before the card the model
//!   returned through ELR and SPSR of the normal level (D), which held
//!   the address of an older interrupt. Mark TR: one trace, and no open
//!   text. `ERETAA` and `ERETAB` follow the same bank (D: no guest runs
//!   one while guarded).
//! - **The guarded EL0.** A return of a guarded level whose SPSR names EL0
//!   keeps the guarded state: EL0 runs guarded. The page table monitor of
//!   macOS 27.3.1 runs the trusted execution monitor so (phase macos-m1,
//!   card #3258, G1455). m1n1's emulation of the guarded levels for that
//!   monitor (`src/hv/hv_sprr.c`, at `1c6e5d891462`) gives the rules: an
//!   exception from there is taken to the guarded level, through its bank
//!   and with ASPSR 1, and the rights of EL0 are the GL bits of the EL0
//!   permission register. The entries of the TLB of the guarded state go at
//!   each way between the guarded level and its EL0 (D: no cost was
//!   measured yet). The kernel of 13.5 never returns to a guarded EL0. Ours
//!   (D): an unprivileged access of the guarded level itself keeps the EL
//!   bits, as before.
//!
//! Marks (S1 of the design): E by m1n1 for the SPRR permissions that it
//! writes, the enable bits, `genter`, `gexit`, the setup of both guarded
//! levels and the `_EL12` and `_GL12` forms. D for what no guest of the
//! card does: the lock bits of `SPRR_CONFIG_EL1` (bit 1 makes the register
//! keep its value; bit 4 does so for the EL0 permissions, bit 5 for those
//! of EL1 and EL2, each but for the bits that the masks open; each holds
//! against a write from the normal level only, see "The locks" above), exceptions taken while guarded, `at_as1elx`, and the
//! levels at which `TPIDR_GL2` is defined, that `TPIDR_GL1` at EL2 reaches
//! the same word (the list has no `TPIDR_GL12`, and m1n1's hypervisor
//! redirects no thread pointer, so on the chip the two may be apart; no
//! guest of ours writes `TPIDR_GL1` at EL2), and the
//! choices that no open text settles and that are ours: `genter` masks
//! D, A, I and F and selects SP_ELx as an exception entry does; a `gexit`
//! whose SPSR names another level sets PSTATE.IL and stays at the level;
//! an exception from a guarded level to a higher one leaves the guarded
//! state (its `ERET` comes back to the normal level); the abort entry is stored and no exception takes it,
//! since m1n1 points it at the same handler as the synchronous vectors of
//! VBAR_GL.
//!
//! Sources read: W1, the Asahi pages "SPRR and GXF" (the index, the table
//! of the sixteen values, the registers and their encodings, the enable
//! bits) and "Apple Proprietary Instructions" (the words of `genter`,
//! `gexit` and `at_as1elx`, the immediate of `genter` in ESR); W2, m1n1
//! v1.9.9 (MIT): `src/cpu_regs.h` for the encodings of the `_EL12`,
//! `_EL02` and `_GL12` forms, the lock bits, ASPSR and the GXF bit of
//! `AIDR_EL1`, `src/gxf.c` and `src/gxf_asm.S` for how it sets up and
//! calls the guarded levels, and `src/memory.c` for the permissions that
//! it writes, and `proxyclient/m1n1/apple_regs.json` for the name and the
//! encoding of `TPIDR_GL2`; W3, Sven Peter's post "Apple Silicon
//! Hardware Secrets: SPRR and Guarded Exception Levels (GXF)", for the
//! access from EL0. Read for facts, nothing copied. No Arm text and no QEMU
//! source (X1, X2): QEMU has no GXF.

use crate::state::{Context, State, slot};
use crate::stored::{self, Source};
use crate::sysreg::{Extensions, encoding};

/// The bits of `SPRR_CONFIG_EL1`.
pub mod config {
    /// SPRR is on.
    pub const EN: u64 = 1;
    /// The register keeps its value against the normal level (D).
    pub const LOCK_CONFIG: u64 = 1 << 1;
    /// The EL0 permission registers keep their values against the normal
    /// level and EL0, but for the bits that their mask register opens
    /// ([`super::open`], the module text, "The masks").
    pub const LOCK_PERM_EL0: u64 = 1 << 4;
    /// The EL1 and EL2 permission registers keep their values against the
    /// normal level, but for the bits that their mask register opens: a
    /// write from the guarded level is kept (macos-m1 MC6f).
    pub const LOCK_PERM_EL1: u64 = 1 << 5;
    /// The bits that the register has.
    pub const MASK: u64 = EN | LOCK_CONFIG | LOCK_PERM_EL0 | LOCK_PERM_EL1;
}

/// `GXF_CONFIG_EL1` bit 0: GXF is on.
pub const GXF_EN: u64 = 1;

/// The bit of `AIDR_EL1` that says that the CPU has GXF (m1n1's
/// `AIDR_EL1_GXF`).
pub const AIDR_GXF: u64 = 1 << 16;

/// The words of the Apple instructions of GXF (W1).
pub const GEXIT: u32 = 0x0020_1400;
pub const GENTER: u32 = 0x0020_1420;
pub const AT_AS1ELX: u32 = 0x0020_1440;

/// The rights of the normal level in each of the sixteen values of a
/// field, as the bits `mmu::flag::PR`, `PW` and `PX` (read 1, write 2,
/// execute 4). Two values change what their EL bits say where the GL bits
/// are those of W1's exceptions: 0111 gives the normal level nothing and
/// 1001 execute alone.
pub const EL_RIGHTS: [u8; 16] = [0, 5, 1, 3, 0, 5, 1, 0, 0, 4, 1, 3, 0, 5, 1, 3];
/// The rights of the guarded level in each value: its bits 3 and 2.
pub const GL_RIGHTS: [u8; 16] = [0, 0, 0, 0, 5, 5, 5, 5, 1, 1, 1, 1, 3, 3, 3, 3];

/// The index of SPRR for a leaf: AP[2] (no write), AP[1] (EL0), UXN and
/// PXN as the bits 3 to 0.
#[inline]
pub fn index(read_only: bool, user: bool, uxn: bool, pxn: bool) -> usize {
    usize::from(read_only) << 3 | usize::from(user) << 2 | usize::from(uxn) << 1 | usize::from(pxn)
}

/// The field of `index` in a permission register.
#[inline]
pub fn field(register: u64, index: usize) -> usize {
    (register >> (4 * index)) as usize & 15
}

/// The bits of a permission register that a write changes under its lock,
/// from its mask register (the module text, "The masks"): the bit `b` of
/// the mask pair of the index `i`, bit `2 * i + b` of the mask, opens the
/// bit `b` of the field `i`, bit `4 * i + b` of the permission register.
#[inline]
pub fn open(mask: u64) -> u64 {
    let mut bits = 0;
    for index in 0..16 {
        bits |= (mask >> (2 * index) & 3) << (4 * index);
    }
    bits
}

/// The permission registers that a regime uses while SPRR is on: what the
/// walk needs (`mmu::Controls::sprr`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Sprr {
    /// The register of the privileged level of the regime: EL1, or EL2 in
    /// the regime EL2&0.
    pub privileged: u64,
    /// The register of the EL0 of the regime.
    pub user: u64,
    /// The privileged level runs guarded: its rights are the GL bits. Set
    /// for its EL0 guarded too, which has the entries of the guarded state.
    pub guarded: bool,
    /// EL0 runs, and guarded: its rights are the GL bits of its register
    /// (the module text, "The guarded EL0").
    pub user_guarded: bool,
}

impl Sprr {
    /// The rights of the privileged level and of EL0 for a leaf of
    /// `index`, as `mmu::flag` bits: PR, PW, PX and UR, UW, UX.
    #[inline]
    pub fn flags(&self, index: usize) -> u8 {
        let privileged = field(self.privileged, index);
        let rights = if self.guarded {
            GL_RIGHTS[privileged]
        } else {
            EL_RIGHTS[privileged]
        };
        rights | self.user_rights()[field(self.user, index)] << 3
    }

    /// The table that gives the rights of EL0.
    #[inline]
    fn user_rights(&self) -> &'static [u8; 16] {
        if self.user_guarded {
            &GL_RIGHTS
        } else {
            &EL_RIGHTS
        }
    }

    /// The right to execute of each index, and no other right: a byte for
    /// each with that of the privileged level, of its guarded state and of
    /// EL0, whichever state is the one of now. Two values that agree here
    /// differ only in what may be read and written (card #3048).
    pub fn executable(&self) -> [u8; 16] {
        std::array::from_fn(|index| {
            let privileged = field(self.privileged, index);
            let user = field(self.user, index);
            [
                EL_RIGHTS[privileged],
                GL_RIGHTS[privileged],
                self.user_rights()[user],
            ]
            .iter()
            .fold(0, |bits, rights| bits << 1 | rights >> 2 & 1)
        })
    }
}

/// The registers of one guarded level that the instructions and the
/// exceptions use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Bank {
    pub tpidr: u64,
    pub vbar: u64,
    pub spsr: u64,
    /// Bit 0: `gexit` returns to the guarded level.
    pub aspsr: u64,
    pub esr: u64,
    pub elr: u64,
    pub far: u64,
}

/// The permission registers by their place in `Gxf::perm`.
pub mod perm {
    /// The EL0 of the regime EL1&0.
    pub const EL0: usize = 0;
    pub const EL1: usize = 1;
    /// The EL0 of the regime EL2&0.
    pub const EL20: usize = 2;
    pub const EL2: usize = 3;
}

/// The state of SPRR and GXF of one CPU. The places of the levels are 0
/// for EL1 and GL1, 1 for EL2 and GL2.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Gxf {
    /// The current level runs guarded: GL1 at EL1, GL2 at EL2.
    pub guarded: bool,
    pub sprr_config: u64,
    pub gxf_config: u64,
    /// The permission registers (`perm`).
    pub perm: [u64; 4],
    /// The mask register of each permission register, at the same place
    /// (`perm`): what a write changes under the lock ([`open`]).
    pub mask: [u64; 4],
    /// `GXF_ENTER` and `GXF_ABORT` of each level.
    pub enter: [u64; 2],
    pub abort: [u64; 2],
    pub banks: [Bank; 2],
    /// The stack pointer of the side of each level that does not run: of
    /// GLx while the level runs normal, of ELx while it runs guarded. The
    /// slot SP_ELx always holds the stack pointer of the side that runs.
    pub sp_aside: [u64; 2],
}

/// The count of words of `Gxf::words`.
pub const WORDS: usize = 1 + 2 + 4 + 2 + 2 + 2 * 7 + 2 + 4;

/// The count of words of a state saved before the mask registers were part
/// of it (phase macos-m1, card #2784): `Gxf::of_words` takes it with the
/// masks 0.
pub const WORDS_BEFORE_MASKS: usize = WORDS - 4;

impl Gxf {
    /// SPRR is on.
    #[inline]
    pub fn sprr_on(&self) -> bool {
        self.sprr_config & config::EN != 0
    }

    /// GXF is on.
    #[inline]
    pub fn gxf_on(&self) -> bool {
        self.gxf_config & GXF_EN != 0
    }

    /// The state as words, for a snapshot.
    pub fn words(&self) -> Vec<u64> {
        let mut words = vec![u64::from(self.guarded), self.sprr_config, self.gxf_config];
        words.extend(self.perm);
        words.extend(self.enter);
        words.extend(self.abort);
        for bank in &self.banks {
            words.extend([
                bank.tpidr, bank.vbar, bank.spsr, bank.aspsr, bank.esr, bank.elr, bank.far,
            ]);
        }
        words.extend(self.sp_aside);
        words.extend(self.mask);
        words
    }

    /// The state of `words`. `None`: another count, or a value outside
    /// what the state can hold. The words of a state saved before the mask
    /// registers were here ([`WORDS_BEFORE_MASKS`]) give masks of 0.
    pub fn of_words(words: &[u64]) -> Option<Self> {
        if !matches!(words.len(), WORDS | WORDS_BEFORE_MASKS) || words[0] > 1 {
            return None;
        }
        let mut at = words.iter().copied();
        let mut next = || at.next().unwrap_or(0);
        let guarded = next() == 1;
        let sprr_config = next();
        let gxf_config = next();
        let perm = [next(), next(), next(), next()];
        let enter = [next(), next()];
        let abort = [next(), next()];
        let mut bank = || Bank {
            tpidr: next(),
            vbar: next(),
            spsr: next(),
            aspsr: next(),
            esr: next(),
            elr: next(),
            far: next(),
        };
        let banks = [bank(), bank()];
        let sp_aside = [next(), next()];
        let mask = [next(), next(), next(), next()];
        Some(Self {
            guarded,
            sprr_config,
            gxf_config,
            perm,
            mask,
            enter,
            abort,
            banks,
            sp_aside,
        })
    }
}

/// Whether the CPU model of `state` has SPRR and GXF.
#[inline]
pub fn present(state: &State) -> bool {
    state.system.model.extensions.contains(Extensions::GXF)
}

/// The permissions that the walk of `regime` takes, while SPRR is on: of
/// EL1 and EL0 for EL1&0, of EL2 and the EL0 of EL2&0 for EL2&0 (`el2`).
/// `None` on a model without SPRR and while it is off.
#[inline]
pub fn sprr(state: &State, el2: bool) -> Option<Sprr> {
    let gxf = &state.gxf;
    if !gxf.sprr_on() || !present(state) {
        return None;
    }
    let (privileged, user) = if el2 {
        (perm::EL2, perm::EL20)
    } else {
        (perm::EL1, perm::EL0)
    };
    // Only the current level can be guarded, or the EL0 of its regime.
    let level = if el2 { 2 } else { 1 };
    let el = state.context.el;
    Some(Sprr {
        privileged: gxf.perm[privileged],
        user: gxf.perm[user],
        guarded: gxf.guarded && (el == level || el == 0),
        user_guarded: gxf.guarded && el == 0,
    })
}

const fn apple(op1: u16, crm: u16, op2: u16) -> u16 {
    encoding(3, op1, 15, crm, op2)
}

pub const SPRR_CONFIG_EL1: u16 = apple(6, 1, 0);
pub const GXF_CONFIG_EL1: u16 = apple(6, 1, 2);
pub const SPRR_PERM_EL0: u16 = apple(6, 1, 5);
pub const SPRR_PERM_EL1: u16 = apple(6, 1, 6);
pub const SPRR_PERM_EL02: u16 = apple(4, 5, 2);
pub const SPRR_PERM_EL12: u16 = apple(6, 15, 7);
/// The mask of the EL0 permission register of the current level (m1n1's
/// `apple_regs.json`).
pub const SPRR_UMPRR_EL1: u16 = apple(6, 3, 0);
/// The mask of the permission register of the current level.
pub const SPRR_PMPRR_EL1: u16 = apple(6, 3, 1);
pub const GXF_STATUS_EL1: u16 = apple(6, 8, 0);
pub const GXF_ENTER_EL1: u16 = apple(6, 8, 1);
pub const GXF_ABORT_EL1: u16 = apple(6, 8, 2);
pub const GXF_ENTER_EL12: u16 = apple(6, 15, 2);
pub const GXF_ABORT_EL12: u16 = apple(6, 15, 3);
pub const TPIDR_GL1: u16 = apple(6, 10, 1);
pub const VBAR_GL1: u16 = apple(6, 10, 2);
pub const SPSR_GL1: u16 = apple(6, 10, 3);
pub const ASPSR_GL1: u16 = apple(6, 10, 4);
pub const ESR_GL1: u16 = apple(6, 10, 5);
pub const ELR_GL1: u16 = apple(6, 10, 6);
pub const FAR_GL1: u16 = apple(6, 10, 7);
pub const VBAR_GL12: u16 = apple(6, 9, 2);
pub const SPSR_GL12: u16 = apple(6, 9, 3);
pub const ASPSR_GL12: u16 = apple(6, 9, 4);
pub const ESR_GL12: u16 = apple(6, 9, 5);
pub const ELR_GL12: u16 = apple(6, 9, 6);
pub const SP_GL12: u16 = apple(6, 10, 0);
/// The thread pointer of GL2 by its own name (m1n1's `apple_regs.json`).
pub const TPIDR_GL2: u16 = apple(6, 11, 1);

/// Every register of SPRR and GXF, with its name, for a machine and a log.
pub const REGISTERS: [(&str, u16); 27] = [
    ("SPRR_CONFIG_EL1", SPRR_CONFIG_EL1),
    ("GXF_CONFIG_EL1", GXF_CONFIG_EL1),
    ("SPRR_PERM_EL0", SPRR_PERM_EL0),
    ("SPRR_PERM_EL1", SPRR_PERM_EL1),
    ("SPRR_PERM_EL02", SPRR_PERM_EL02),
    ("SPRR_PERM_EL12", SPRR_PERM_EL12),
    ("SPRR_UMPRR_EL1", SPRR_UMPRR_EL1),
    ("SPRR_PMPRR_EL1", SPRR_PMPRR_EL1),
    ("GXF_STATUS_EL1", GXF_STATUS_EL1),
    ("GXF_ENTER_EL1", GXF_ENTER_EL1),
    ("GXF_ABORT_EL1", GXF_ABORT_EL1),
    ("GXF_ENTER_EL12", GXF_ENTER_EL12),
    ("GXF_ABORT_EL12", GXF_ABORT_EL12),
    ("TPIDR_GL1", TPIDR_GL1),
    ("VBAR_GL1", VBAR_GL1),
    ("SPSR_GL1", SPSR_GL1),
    ("ASPSR_GL1", ASPSR_GL1),
    ("ESR_GL1", ESR_GL1),
    ("ELR_GL1", ELR_GL1),
    ("FAR_GL1", FAR_GL1),
    ("VBAR_GL12", VBAR_GL12),
    ("SPSR_GL12", SPSR_GL12),
    ("ASPSR_GL12", ASPSR_GL12),
    ("ESR_GL12", ESR_GL12),
    ("ELR_GL12", ELR_GL12),
    ("SP_GL12", SP_GL12),
    ("TPIDR_GL2", TPIDR_GL2),
];

/// Whether `encoding` is a register of SPRR and GXF: on a model with GXF
/// the core answers it, and a machine's register hook never sees it.
pub fn owns(encoding: u16) -> bool {
    REGISTERS.iter().any(|(_, e)| *e == encoding)
}

/// A field of a guarded bank.
#[derive(Clone, Copy)]
enum Field {
    Tpidr,
    Vbar,
    Spsr,
    Aspsr,
    Esr,
    Elr,
    Far,
    Sp,
}

/// What a name reaches.
#[derive(Clone, Copy)]
enum Name {
    SprrConfig,
    GxfConfig,
    Status,
    /// A permission register: of EL0 when `el0`.
    Perm {
        el0: bool,
    },
    /// The mask register of a permission register: of EL0's when `el0`.
    Mask {
        el0: bool,
    },
    Enter,
    Abort,
    Bank(Field),
}

/// The level whose register a name reaches.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reach {
    /// The current level: the `_EL1`, `_EL0` and `_GL1` names.
    Current,
    /// EL1 and GL1 from EL2: the `_EL12`, `_EL02` and `_GL12` names.
    Lower,
    /// EL2 and GL2 by their own names: the `_GL2` names.
    El2,
}

/// The register that `encoding` names, and the level that the name reaches.
fn name(encoding: u16) -> Option<(Name, Reach)> {
    use Reach::{Current, El2, Lower};
    Some(match encoding {
        SPRR_CONFIG_EL1 => (Name::SprrConfig, Current),
        GXF_CONFIG_EL1 => (Name::GxfConfig, Current),
        GXF_STATUS_EL1 => (Name::Status, Current),
        SPRR_PERM_EL0 => (Name::Perm { el0: true }, Current),
        SPRR_PERM_EL1 => (Name::Perm { el0: false }, Current),
        SPRR_PERM_EL02 => (Name::Perm { el0: true }, Lower),
        SPRR_PERM_EL12 => (Name::Perm { el0: false }, Lower),
        SPRR_UMPRR_EL1 => (Name::Mask { el0: true }, Current),
        SPRR_PMPRR_EL1 => (Name::Mask { el0: false }, Current),
        GXF_ENTER_EL1 => (Name::Enter, Current),
        GXF_ABORT_EL1 => (Name::Abort, Current),
        GXF_ENTER_EL12 => (Name::Enter, Lower),
        GXF_ABORT_EL12 => (Name::Abort, Lower),
        TPIDR_GL1 => (Name::Bank(Field::Tpidr), Current),
        VBAR_GL1 => (Name::Bank(Field::Vbar), Current),
        SPSR_GL1 => (Name::Bank(Field::Spsr), Current),
        ASPSR_GL1 => (Name::Bank(Field::Aspsr), Current),
        ESR_GL1 => (Name::Bank(Field::Esr), Current),
        ELR_GL1 => (Name::Bank(Field::Elr), Current),
        FAR_GL1 => (Name::Bank(Field::Far), Current),
        VBAR_GL12 => (Name::Bank(Field::Vbar), Lower),
        SPSR_GL12 => (Name::Bank(Field::Spsr), Lower),
        ASPSR_GL12 => (Name::Bank(Field::Aspsr), Lower),
        ESR_GL12 => (Name::Bank(Field::Esr), Lower),
        ELR_GL12 => (Name::Bank(Field::Elr), Lower),
        SP_GL12 => (Name::Bank(Field::Sp), Lower),
        TPIDR_GL2 => (Name::Bank(Field::Tpidr), El2),
        _ => return None,
    })
}

/// A register of SPRR and GXF that a block reads inside itself, as a word
/// of `Gxf` (card #3123). `at` counts the words as `place_of` does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Word {
    at: u8,
}

/// The count of the words that `Word` names: both configurations, the four
/// permission registers and their masks, `GXF_ENTER` and `GXF_ABORT` of each
/// level, the seven registers of each bank, and the stack pointer of GL1.
const STORED_WORDS: u8 = 2 + 4 + 4 + 2 + 2 + 2 * 7 + 1;

impl Word {
    const SPRR_CONFIG: Self = Self { at: 0 };
    const GXF_CONFIG: Self = Self { at: 1 };
    const PERM: u8 = 2;
    const MASK: u8 = 6;
    const ENTER: u8 = 10;
    const ABORT: u8 = 12;
    const BANKS: u8 = 14;
    const SP_GL1: Self = Self { at: 28 };

    fn new(first: u8, index: usize) -> Self {
        Self {
            at: first + index as u8,
        }
    }

    /// The number of the word, from 0.
    pub fn index(self) -> usize {
        self.at.into()
    }

    /// The word of the number `index`.
    pub fn of_index(index: usize) -> Option<Self> {
        let at = u8::try_from(index).ok()?;
        (at < STORED_WORDS).then_some(Self { at })
    }

    /// The offset of the word in `Gxf`.
    pub fn offset(self) -> usize {
        use std::mem::offset_of;
        let word = |field: usize, first: u8| field + 8 * usize::from(self.at - first);
        match self.at {
            0 => offset_of!(Gxf, sprr_config),
            1 => offset_of!(Gxf, gxf_config),
            2..6 => word(offset_of!(Gxf, perm), Self::PERM),
            6..10 => word(offset_of!(Gxf, mask), Self::MASK),
            10..12 => word(offset_of!(Gxf, enter), Self::ENTER),
            12..14 => word(offset_of!(Gxf, abort), Self::ABORT),
            14..28 => {
                let at = usize::from(self.at - Self::BANKS);
                offset_of!(Gxf, banks)
                    + at / 7 * size_of::<Bank>()
                    + [
                        offset_of!(Bank, tpidr),
                        offset_of!(Bank, vbar),
                        offset_of!(Bank, spsr),
                        offset_of!(Bank, aspsr),
                        offset_of!(Bank, esr),
                        offset_of!(Bank, elr),
                        offset_of!(Bank, far),
                    ][at % 7]
            }
            _ => offset_of!(Gxf, sp_aside),
        }
    }
}

impl Gxf {
    /// Give a word that a block writes the value `value` ([`target`]).
    pub fn set_word(&mut self, word: Word, value: u64) {
        let index = |first: u8| usize::from(word.at - first);
        match word.at {
            0 => self.sprr_config = value,
            1 => self.gxf_config = value,
            2..6 => self.perm[index(Word::PERM)] = value,
            6..10 => self.mask[index(Word::MASK)] = value,
            10..12 => self.enter[index(Word::ENTER)] = value,
            12..14 => self.abort[index(Word::ABORT)] = value,
            14..28 => {
                let bank = &mut self.banks[index(Word::BANKS) / 7];
                *[
                    &mut bank.tpidr,
                    &mut bank.vbar,
                    &mut bank.spsr,
                    &mut bank.aspsr,
                    &mut bank.esr,
                    &mut bank.elr,
                    &mut bank.far,
                ][index(Word::BANKS) % 7] = value;
            }
            _ => self.sp_aside[0] = value,
        }
    }

    /// The value of a word that a block reads.
    pub fn word(&self, word: Word) -> u64 {
        let index = |first: u8| usize::from(word.at - first);
        match word.at {
            0 => self.sprr_config,
            1 => self.gxf_config,
            2..6 => self.perm[index(Word::PERM)],
            6..10 => self.mask[index(Word::MASK)],
            10..12 => self.enter[index(Word::ENTER)],
            12..14 => self.abort[index(Word::ABORT)],
            14..28 => {
                let bank = &self.banks[index(Word::BANKS) / 7];
                [
                    bank.tpidr, bank.vbar, bank.spsr, bank.aspsr, bank.esr, bank.elr, bank.far,
                ][index(Word::BANKS) % 7]
            }
            _ => self.sp_aside[0],
        }
    }
}

/// Where a block of `context` reads the register `encoding` of SPRR and GXF
/// from: what `access` gives an `MRS` there, by the same rules. `None`: the
/// loop answers, as it does for EL0, for a name that the level does not
/// have, and for every one while SPRR (the permissions) or GXF (the rest)
/// is off, where some names still read.
pub fn source(encoding: u16, context: Context) -> Option<Source> {
    let (name, reach) = name(encoding)?;
    let level = match (context.el, reach) {
        (0, _) | (1, Reach::Lower | Reach::El2) => return None,
        (1, Reach::Current) | (_, Reach::Lower) => 0,
        _ => 1,
    };
    let word = match name {
        Name::Perm { el0 } if context.sprr => Word::new(Word::PERM, place(el0, level)),
        Name::Mask { el0 } if context.sprr => Word::new(Word::MASK, place(el0, level)),
        Name::SprrConfig if context.sprr => Word::SPRR_CONFIG,
        _ if !context.gxf => return None,
        Name::Status => return Some(Source::Word(stored::Word::Guarded)),
        Name::GxfConfig => Word::GXF_CONFIG,
        Name::Enter => Word::new(Word::ENTER, level),
        Name::Abort => Word::new(Word::ABORT, level),
        Name::Bank(Field::Sp) => Word::SP_GL1,
        Name::Bank(field) => Word::new(
            Word::BANKS,
            7 * level
                + match field {
                    Field::Tpidr => 0,
                    Field::Vbar => 1,
                    Field::Spsr => 2,
                    Field::Aspsr => 3,
                    Field::Esr => 4,
                    Field::Elr => 5,
                    Field::Far => 6,
                    Field::Sp => unreachable!("taken above"),
                },
        ),
        Name::Perm { .. } | Name::Mask { .. } | Name::SprrConfig => return None,
    };
    Some(Source::Word(stored::Word::Gxf(word)))
}

/// Where an `MSR` of `encoding` in a block of `context` stores its value: a
/// register of a guarded bank, which only an entry to its level, a return
/// from it and an `MRS` read (card #3784). No translation, no context of a
/// block and no interrupt follows from one, and nothing locks it. `None`: the
/// thunk or the loop runs the write.
pub fn target(encoding: u16, context: Context) -> Option<Source> {
    match name(encoding)?.0 {
        Name::Enter | Name::Abort | Name::Bank(_) => source(encoding, context),
        _ => None,
    }
}

/// An `MRS` (`write` `None`) or `MSR` of `encoding`. `None`: not a register
/// of SPRR and GXF, or a model without them. `Some(None)`: the access is
/// undefined. `Some(Some(value))`: what an `MRS` reads. A write can change
/// the translation: the caller gives the MMU the state again.
pub fn access(state: &mut State, encoding: u16, write: Option<u64>) -> Option<Option<u64>> {
    if !present(state) {
        return None;
    }
    let done = access_word(state, encoding, write);
    // A block names in its context whether SPRR and GXF are on.
    if write.is_some() && matches!(encoding, SPRR_CONFIG_EL1 | GXF_CONFIG_EL1) {
        state.refresh();
    }
    done
}

/// What `access` does on a model with SPRR and GXF.
fn access_word(state: &mut State, encoding: u16, write: Option<u64>) -> Option<Option<u64>> {
    let (name, reach) = name(encoding)?;
    let el = state.context.el;
    // The place of the level that the name reaches. EL1 has no name for a
    // register of EL2.
    let level = match (el, reach) {
        // EL0 has one name, the permission register of its own level,
        // while SPRR is on (the module text, "EL0").
        (0, Reach::Current) if matches!(name, Name::Perm { el0: true }) && state.gxf.sprr_on() => {
            let at = if state.host() { perm::EL20 } else { perm::EL0 };
            let gxf = &mut state.gxf;
            if let Some(value) = write {
                let keep = if gxf.sprr_config & config::LOCK_PERM_EL0 != 0 {
                    !open(gxf.mask[at])
                } else {
                    0
                };
                gxf.perm[at] = gxf.perm[at] & keep | value & !keep;
            }
            return Some(Some(gxf.perm[at]));
        }
        (0, _) | (1, Reach::Lower | Reach::El2) => return Some(None),
        (1, Reach::Current) | (_, Reach::Lower) => 0,
        _ => 1,
    };
    let gxf = &mut state.gxf;
    // A lock holds against the normal level only: the guarded level
    // writes past it (the module text, "The locks").
    let locked = |gxf: &Gxf, lock: u64| !gxf.guarded && gxf.sprr_config & lock != 0;
    Some(match name {
        Name::SprrConfig => {
            if let Some(value) = write
                && !locked(gxf, config::LOCK_CONFIG)
            {
                gxf.sprr_config = value & config::MASK;
            }
            Some(gxf.sprr_config)
        }
        Name::GxfConfig => match write {
            Some(_) if !gxf.sprr_on() => None,
            Some(value) => {
                gxf.gxf_config = value & GXF_EN;
                Some(gxf.gxf_config)
            }
            None => Some(gxf.gxf_config),
        },
        Name::Status => match write {
            Some(_) => None,
            None => Some(u64::from(gxf.guarded)),
        },
        Name::Mask { el0 } => Some(*store(&mut gxf.mask[place(el0, level)], write)),
        Name::Perm { .. } if !gxf.sprr_on() => None,
        Name::Perm { el0 } => {
            let at = place(el0, level);
            let lock = if el0 {
                config::LOCK_PERM_EL0
            } else {
                config::LOCK_PERM_EL1
            };
            if let Some(value) = write {
                let keep = if locked(gxf, lock) {
                    !open(gxf.mask[at])
                } else {
                    0
                };
                gxf.perm[at] = gxf.perm[at] & keep | value & !keep;
            }
            Some(gxf.perm[at])
        }
        _ if !gxf.gxf_on() => None,
        Name::Enter => Some(*store(&mut gxf.enter[level], write)),
        Name::Abort => Some(*store(&mut gxf.abort[level], write)),
        Name::Bank(Field::Sp) => {
            // SP_GL12 at EL2: GL1 runs only at EL1, so its stack pointer
            // is aside.
            Some(*store(&mut gxf.sp_aside[0], write))
        }
        Name::Bank(field) => {
            let bank = &mut gxf.banks[level];
            let word = match field {
                Field::Tpidr => &mut bank.tpidr,
                Field::Vbar => &mut bank.vbar,
                Field::Spsr => &mut bank.spsr,
                Field::Aspsr => &mut bank.aspsr,
                Field::Esr => &mut bank.esr,
                Field::Elr => &mut bank.elr,
                Field::Far => &mut bank.far,
                Field::Sp => unreachable!("taken above"),
            };
            Some(*store(word, write))
        }
    })
}

/// The place in `Gxf::perm` and `Gxf::mask` of the register of EL0
/// (`el0`) or of the privileged level, of the level at `level`: 0 for
/// EL1, 1 for EL2.
fn place(el0: bool, level: usize) -> usize {
    match (el0, level) {
        (true, 0) => perm::EL0,
        (false, 0) => perm::EL1,
        (true, _) => perm::EL20,
        (false, _) => perm::EL2,
    }
}

fn store(word: &mut u64, write: Option<u64>) -> &mut u64 {
    if let Some(value) = write {
        *word = value;
    }
    word
}

/// The slot of the stack pointer of level `el`, 1 or 2.
fn sp_slot(el: u8) -> usize {
    if el == 2 { slot::SP_EL2 } else { slot::SP_EL1 }
}

/// Make the current level, 1 or 2, run guarded or not: the stack pointers
/// of its two sides change places.
pub fn set_guarded(state: &mut State, guarded: bool) {
    if state.gxf.guarded == guarded {
        return;
    }
    let el = state.context.el;
    debug_assert!(el != 0, "EL0 has no guarded level");
    let at = usize::from(el) - 1;
    let sp = sp_slot(el);
    let running = state.slots[sp] as u64;
    state.slots[sp] = u128::from(state.gxf.sp_aside[at]);
    state.gxf.sp_aside[at] = running;
    state.gxf.guarded = guarded;
}

/// `genter` with the immediate `immediate` at `pc`. `false`: it is
/// undefined here (a model without GXF, GXF off, EL0, or guarded already),
/// and nothing changed. The caller gives the MMU the state again.
pub fn genter(state: &mut State, pc: u64, immediate: u32) -> bool {
    let el = state.context.el;
    if !present(state) || !state.gxf.gxf_on() || el == 0 || state.gxf.guarded {
        return false;
    }
    let at = usize::from(el) - 1;
    let saved = u64::from(state.cpsr());
    let bank = &mut state.gxf.banks[at];
    bank.elr = pc.wrapping_add(4);
    bank.spsr = saved;
    bank.aspsr = 0;
    bank.esr = u64::from(immediate & 0x1f);
    let target = state.gxf.enter[at];
    set_guarded(state, true);
    state.daif = 0xf;
    state.context.sp_sel = true;
    state.btype = 0;
    state.refresh();
    state.set_pc(target);
    true
}

/// `gexit`. `false`: it is undefined here (not guarded), and nothing
/// changed. The caller gives the MMU the state again.
pub fn gexit(state: &mut State) -> bool {
    let el = state.context.el;
    if !present(state) || !state.gxf.guarded || el == 0 {
        return false;
    }
    let bank = state.gxf.banks[usize::from(el) - 1];
    set_guarded(state, bank.aspsr & 1 != 0);
    let level = (bank.spsr >> 2) as u8 & 3;
    // A saved PSTATE of another level or of no state of this CPU: the
    // level stays, and the next instruction takes the Illegal Execution
    // State exception (D).
    if level != el || !state.set_cpsr(bank.spsr as u32) {
        state.il = true;
    }
    state.set_pc(state.untagged(bank.elr));
    true
}

/// The bank that an exception return goes through while the current level
/// runs guarded: its ELR and SPSR take the place of those of the level
/// (TR, phase macos-m1 card #2723). `None`: the level runs normal.
pub fn return_bank(state: &State) -> Option<&Bank> {
    let el = state.context.el;
    (state.gxf.guarded && el != 0).then(|| &state.gxf.banks[usize::from(el) - 1])
}

/// Where an exception taken to `target` from the current level goes: `Some`
/// with the guarded bank of the level when it is taken there, from the
/// guarded level to itself or from its guarded EL0 (G1455 of phase
/// macos-m1). An exception from a guarded EL1 to EL2 leaves the guarded
/// state first (D). Called before the entry changes the level.
pub fn entry_bank(state: &mut State, target: u8) -> Option<usize> {
    if !state.gxf.guarded {
        return None;
    }
    let el = state.context.el;
    if target == el || el == 0 {
        return Some(usize::from(target) - 1);
    }
    set_guarded(state, false);
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The table of W1, as its text gives it: the EL and the GL rights of
    /// each value in "rwx" form.
    #[test]
    fn the_sixteen_values_give_the_rights_of_the_table() {
        let table = [
            ("---", "---"),
            ("r-x", "---"),
            ("r--", "---"),
            ("rw-", "---"),
            ("---", "r-x"),
            ("r-x", "r-x"),
            ("r--", "r-x"),
            ("---", "r-x"),
            ("---", "r--"),
            ("--x", "r--"),
            ("r--", "r--"),
            ("rw-", "r--"),
            ("---", "rw-"),
            ("r-x", "rw-"),
            ("r--", "rw-"),
            ("rw-", "rw-"),
        ];
        let rights = |text: &str| {
            let b = text.as_bytes();
            u8::from(b[0] == b'r') | u8::from(b[1] == b'w') << 1 | u8::from(b[2] == b'x') << 2
        };
        for (value, (el, gl)) in table.iter().enumerate() {
            assert_eq!(EL_RIGHTS[value], rights(el), "EL of {value:04b}");
            assert_eq!(GL_RIGHTS[value], rights(gl), "GL of {value:04b}");
        }
    }

    #[test]
    fn the_names_reach_the_registers_of_the_level_under_their_conditions() {
        use crate::sysreg::{APPLE_M1_ICESTORM, V8_5_EL2};
        let mut other = State::reset_as(0, &V8_5_EL2);
        assert_eq!(access(&mut other, SPRR_CONFIG_EL1, None), None, "no GXF");
        let mut state = State::reset_at_el2(0, &APPLE_M1_ICESTORM);
        let at = |state: &mut State, el: u8, encoding: u16, write: Option<u64>| {
            state.context.el = el;
            access(state, encoding, write).expect("a register of GXF")
        };
        // SPRR off: no permission register, no write of GXF_CONFIG_EL1, no
        // bank; the status and the configurations read.
        assert_eq!(at(&mut state, 2, SPRR_PERM_EL1, None), None);
        assert_eq!(at(&mut state, 2, GXF_CONFIG_EL1, Some(1)), None);
        assert_eq!(at(&mut state, 2, GXF_CONFIG_EL1, None), Some(0));
        assert_eq!(at(&mut state, 2, GXF_STATUS_EL1, None), Some(0));
        assert_eq!(at(&mut state, 2, VBAR_GL1, None), None);
        assert_eq!(at(&mut state, 0, SPRR_CONFIG_EL1, None), None, "EL0");
        assert_eq!(
            at(&mut state, 2, SPRR_CONFIG_EL1, Some(!0)),
            Some(config::MASK)
        );
        assert_eq!(state.gxf.sprr_config, config::MASK);
        // Locked: the configuration and the permissions keep their values.
        assert_eq!(
            at(&mut state, 2, SPRR_CONFIG_EL1, Some(0)),
            Some(config::MASK)
        );
        assert_eq!(at(&mut state, 2, SPRR_PERM_EL1, Some(5)), Some(0));
        assert_eq!(at(&mut state, 2, SPRR_PERM_EL0, Some(5)), Some(0));
        assert_eq!(at(&mut state, 2, SPRR_PERM_EL12, Some(5)), Some(0));
        // But for the bits that a mask register opens (card #2784). With
        // the masks 0 nothing changed above. The mask names are stored at
        // EL2 and EL1 with the lock bits set and are undefined at EL0.
        // The values are made up: the pair of the index 9 for the EL0
        // permissions, one bit of the pair of the index 3 for EL2's.
        assert_eq!(at(&mut state, 0, SPRR_UMPRR_EL1, None), None, "EL0");
        assert_eq!(at(&mut state, 0, SPRR_PMPRR_EL1, Some(1)), None, "EL0");
        assert_eq!(at(&mut state, 2, SPRR_UMPRR_EL1, None), Some(0), "reset");
        assert_eq!(
            at(&mut state, 2, SPRR_UMPRR_EL1, Some(3 << 18)),
            Some(3 << 18)
        );
        assert_eq!(
            at(&mut state, 2, SPRR_PMPRR_EL1, Some(2 << 6)),
            Some(2 << 6)
        );
        assert_eq!(state.gxf.mask, [0, 0, 3 << 18, 2 << 6]);
        // A write of every bit changes the open bits and nothing else:
        // the two low bits of the field 9 of EL0's register, the bit 1
        // of the field 3 of EL2's. The registers of EL1, whose masks are
        // 0, keep their values.
        assert_eq!(at(&mut state, 2, SPRR_PERM_EL0, Some(!0)), Some(3 << 36));
        assert_eq!(at(&mut state, 2, SPRR_PERM_EL1, Some(!0)), Some(2 << 12));
        assert_eq!(at(&mut state, 2, SPRR_PERM_EL12, Some(!0)), Some(0));
        assert_eq!(at(&mut state, 2, SPRR_PERM_EL02, Some(!0)), Some(0));
        // A write clears an open bit too, and the mask of the moment
        // counts: with the mask 0 again the register keeps its value.
        assert_eq!(
            at(&mut state, 2, SPRR_PERM_EL0, Some(1 << 36)),
            Some(1 << 36)
        );
        at(&mut state, 2, SPRR_UMPRR_EL1, Some(0));
        assert_eq!(at(&mut state, 2, SPRR_PERM_EL0, Some(!0)), Some(1 << 36));
        // At EL1 the names reach the masks of EL1.
        assert_eq!(at(&mut state, 1, SPRR_PMPRR_EL1, Some(1)), Some(1));
        assert_eq!(
            at(&mut state, 1, SPRR_UMPRR_EL1, Some(1 << 1)),
            Some(1 << 1)
        );
        assert_eq!(state.gxf.mask, [1 << 1, 1, 0, 2 << 6]);
        assert_eq!(at(&mut state, 1, SPRR_PERM_EL1, Some(!0)), Some(1));
        assert_eq!(at(&mut state, 1, SPRR_PERM_EL0, Some(!0)), Some(1 << 1));
        state.gxf.mask = [0; 4];
        state.gxf.perm = [0; 4];
        // The locks hold against the normal level only: the guarded level
        // writes the permissions and the configuration, and the normal
        // level reads what it wrote and still cannot change it.
        state.gxf.guarded = true;
        assert_eq!(at(&mut state, 2, SPRR_PERM_EL1, Some(6)), Some(6));
        assert_eq!(at(&mut state, 2, SPRR_PERM_EL0, Some(7)), Some(7));
        assert_eq!(at(&mut state, 2, SPRR_PERM_EL12, Some(8)), Some(8));
        assert_eq!(
            at(&mut state, 2, SPRR_CONFIG_EL1, Some(config::MASK)),
            Some(config::MASK)
        );
        state.gxf.guarded = false;
        assert_eq!(at(&mut state, 2, SPRR_PERM_EL1, Some(5)), Some(6));
        assert_eq!(at(&mut state, 2, SPRR_PERM_EL0, Some(5)), Some(7));
        assert_eq!(state.gxf.perm, [0, 8, 7, 6]);
        state.gxf.perm = [0; 4];
        state.gxf.sprr_config = config::EN;
        // The names of EL1 reach EL2's at EL2, the _EL12 and _EL02 names
        // EL1's; those are undefined at EL1.
        at(&mut state, 2, SPRR_PERM_EL1, Some(2));
        at(&mut state, 2, SPRR_PERM_EL12, Some(1));
        at(&mut state, 2, SPRR_PERM_EL0, Some(20));
        at(&mut state, 2, SPRR_PERM_EL02, Some(10));
        assert_eq!(state.gxf.perm, [10, 1, 20, 2]);
        assert_eq!(at(&mut state, 1, SPRR_PERM_EL1, None), Some(1));
        assert_eq!(at(&mut state, 1, SPRR_PERM_EL0, None), Some(10));
        assert_eq!(at(&mut state, 1, SPRR_PERM_EL12, None), None);
        // EL0 reaches the permission register of its own level by the one
        // name, read and write: of EL1&0 without TGE, of EL2&0 with it.
        // No other name, and none with SPRR off. Under the lock bit of the
        // EL0 permissions its write changes the bits that the mask opens
        // only, as one from the normal level does. The values are made up.
        assert_eq!(at(&mut state, 0, SPRR_PERM_EL0, None), Some(10));
        assert_eq!(at(&mut state, 0, SPRR_PERM_EL0, Some(11)), Some(11));
        state.system.regs[crate::sysreg::reg::HCR_EL2] |= crate::sysreg::HCR_TGE;
        assert_eq!(at(&mut state, 0, SPRR_PERM_EL0, None), Some(20));
        assert_eq!(at(&mut state, 0, SPRR_PERM_EL0, Some(21)), Some(21));
        state.gxf.sprr_config |= config::LOCK_PERM_EL0;
        assert_eq!(
            at(&mut state, 0, SPRR_PERM_EL0, Some(22 | 3 << 36)),
            Some(21)
        );
        state.gxf.mask[perm::EL20] = 1 << 18;
        assert_eq!(
            at(&mut state, 0, SPRR_PERM_EL0, Some(22 | 3 << 36 | 1 << 20)),
            Some(21 | 1 << 36)
        );
        assert_eq!(at(&mut state, 2, SPRR_PERM_EL0, Some(2 << 36)), Some(21));
        state.gxf.mask[perm::EL20] = 0;
        state.system.regs[crate::sysreg::reg::HCR_EL2] &= !crate::sysreg::HCR_TGE;
        assert_eq!(state.gxf.perm, [11, 1, 21, 2]);
        for other in [
            SPRR_PERM_EL1,
            SPRR_PERM_EL02,
            SPRR_PERM_EL12,
            SPRR_CONFIG_EL1,
            GXF_STATUS_EL1,
        ] {
            assert_eq!(at(&mut state, 0, other, None), None, "EL0");
        }
        state.gxf.sprr_config = 0;
        assert_eq!(at(&mut state, 0, SPRR_PERM_EL0, None), None, "SPRR off");
        state.gxf.sprr_config = config::EN;
        state.gxf.perm = [10, 1, 20, 2];
        at(&mut state, 2, GXF_CONFIG_EL1, Some(!0));
        assert!(state.gxf.gxf_on());
        at(&mut state, 2, VBAR_GL1, Some(0x200));
        at(&mut state, 2, VBAR_GL12, Some(0x100));
        at(&mut state, 2, GXF_ENTER_EL12, Some(0x10));
        at(&mut state, 2, SP_GL12, Some(0x20));
        assert_eq!(state.gxf.banks[1].vbar, 0x200);
        assert_eq!(state.gxf.banks[0].vbar, 0x100);
        assert_eq!(state.gxf.enter, [0x10, 0]);
        assert_eq!(state.gxf.sp_aside[0], 0x20);
        assert_eq!(at(&mut state, 1, VBAR_GL1, None), Some(0x100));
        assert_eq!(at(&mut state, 1, GXF_ENTER_EL1, None), Some(0x10));
        // TPIDR_GL2 is the thread pointer of GL2 by its own name: stored
        // at EL2 on either side, apart from GL1's, and no name at EL1 or
        // EL0.
        assert_eq!(at(&mut state, 2, TPIDR_GL2, None), Some(0), "reset");
        assert_eq!(at(&mut state, 2, TPIDR_GL2, Some(0x77)), Some(0x77));
        at(&mut state, 1, TPIDR_GL1, Some(0x66));
        state.gxf.guarded = true;
        assert_eq!(at(&mut state, 2, TPIDR_GL2, None), Some(0x77));
        state.gxf.guarded = false;
        assert_eq!(
            (state.gxf.banks[0].tpidr, state.gxf.banks[1].tpidr),
            (0x66, 0x77)
        );
        assert_eq!(at(&mut state, 2, TPIDR_GL1, None), Some(0x77));
        assert_eq!(at(&mut state, 1, TPIDR_GL2, None), None, "EL1");
        assert_eq!(at(&mut state, 0, TPIDR_GL2, Some(1)), None, "EL0");
        assert_eq!(state.gxf.banks[1].tpidr, 0x77);
        // With GXF off the bank is not there, by this name too.
        state.gxf.gxf_config = 0;
        assert_eq!(at(&mut state, 2, TPIDR_GL2, None), None, "GXF off");
        state.gxf.gxf_config = GXF_EN;
        assert!(owns(TPIDR_GL2));
        // The SPRR of each regime.
        state.context.el = 2;
        state.gxf.guarded = true;
        let el2 = sprr(&state, true).unwrap();
        assert_eq!((el2.privileged, el2.user, el2.guarded), (2, 20, true));
        let el1 = sprr(&state, false).unwrap();
        assert_eq!((el1.privileged, el1.user, el1.guarded), (1, 10, false));
    }

    #[test]
    fn genter_and_gexit_change_the_side_and_its_stack_pointer() {
        use crate::sysreg::APPLE_M1_ICESTORM;
        let mut state = State::reset_as(0x1000, &APPLE_M1_ICESTORM);
        assert!(!genter(&mut state, 0x1000, 0), "GXF off");
        state.gxf.gxf_config = GXF_EN;
        state.gxf.enter[0] = 0x8000;
        state.gxf.sp_aside[0] = 0x9000;
        state.set_sp(0x7000);
        state.daif = 0;
        assert!(!gexit(&mut state), "not guarded");
        assert!(genter(&mut state, 0x1000, 0x23));
        assert!(state.gxf.guarded);
        assert_eq!(state.pc(), 0x8000);
        assert_eq!(state.sp(), 0x9000);
        assert_eq!(state.daif, 0xf);
        let bank = state.gxf.banks[0];
        assert_eq!(
            (bank.elr, bank.spsr, bank.aspsr, bank.esr),
            (0x1004, 0x5, 0, 3)
        );
        assert!(!genter(&mut state, 0x8000, 0), "guarded already");
        assert!(gexit(&mut state));
        assert!(!state.gxf.guarded);
        assert_eq!((state.pc(), state.sp(), state.daif), (0x1004, 0x7000, 0));
        assert_eq!(state.gxf.sp_aside[0], 0x9000);
        // A saved PSTATE of another level: the level stays and IL is set.
        assert!(genter(&mut state, 0x1004, 0));
        state.gxf.banks[0].spsr = 0x3c0;
        assert!(gexit(&mut state));
        assert!(state.il);
        assert_eq!(state.context.el, 1);
    }

    /// Card #2723 (phase macos-m1, MC6i): an `ERET` while guarded returns
    /// through the guarded bank and stays guarded, with ASPSR 0 and with
    /// ASPSR 1. The normal level's ELR and SPSR are not used and keep
    /// their values. Not guarded, `ERET` uses them as before.
    #[test]
    fn an_eret_while_guarded_returns_through_the_guarded_bank_and_stays_guarded() {
        use crate::exception::{exception_return, return_address};
        use crate::sysreg::{APPLE_M1_ICESTORM, reg};
        for aspsr in [0, 1] {
            let mut state = State::reset_as(0x1000, &APPLE_M1_ICESTORM);
            state.gxf.gxf_config = GXF_EN;
            state.gxf.enter[0] = 0x8000;
            state.gxf.sp_aside[0] = 0x9000;
            state.set_sp(0x7000);
            // Where an older exception of the normal level came from.
            state.system.regs[reg::ELR_EL1] = 0x2000;
            state.system.regs[reg::SPSR_EL1] = 0x3c5;
            assert_eq!(return_address(&state), 0x2000, "not guarded");
            assert!(return_bank(&state).is_none());
            assert!(genter(&mut state, 0x1000, 0));
            // The guarded code names where it goes on: EL1 with SP_EL1,
            // D and F masked, A and I open, and Z of the flags.
            state.gxf.banks[0].elr = 0x8040;
            state.gxf.banks[0].spsr = 0x4000_0245;
            state.gxf.banks[0].aspsr = aspsr;
            assert_eq!(return_address(&state), 0x8040);
            exception_return(&mut state);
            assert_eq!(state.pc(), 0x8040, "ASPSR {aspsr}");
            assert!(state.gxf.guarded, "ASPSR {aspsr}");
            assert_eq!(state.context.el, 1);
            assert!(state.context.sp_sel);
            assert_eq!(state.sp(), 0x9000, "the stack pointer of GL1 still");
            assert_eq!(state.daif, 0x9);
            assert_eq!(state.nzcv(), 0x4);
            assert!(!state.il);
            assert_eq!(state.system.regs[reg::ELR_EL1], 0x2000);
            assert_eq!(state.system.regs[reg::SPSR_EL1], 0x3c5);
            assert_eq!(state.gxf.banks[0].aspsr, aspsr, "ASPSR is not written");
            // `gexit` then leaves through the same bank, by ASPSR.
            state.gxf.banks[0].elr = 0x1004;
            state.gxf.banks[0].spsr = 0x5;
            state.gxf.banks[0].aspsr = 0;
            assert!(gexit(&mut state));
            assert!(!state.gxf.guarded);
            assert_eq!((state.pc(), state.sp()), (0x1004, 0x7000));
            // At the normal level `ERET` takes the level's own registers.
            state.system.regs[reg::SPSR_EL1] = 0x5;
            exception_return(&mut state);
            assert_eq!(state.pc(), 0x2000);
            assert!(!state.gxf.guarded);
        }
    }

    /// The rule of the masks (card #2784): two mask bits for each index,
    /// each opening the bit of the same place in the low half of the
    /// field.
    #[test]
    fn a_mask_bit_opens_the_bit_of_its_place_in_the_low_half_of_the_field() {
        assert_eq!(open(0), 0);
        for index in 0..16 {
            assert_eq!(open(1 << (2 * index)), 1 << (4 * index));
            assert_eq!(open(2 << (2 * index)), 2 << (4 * index));
        }
        assert_eq!(open(0xffff_ffff), 0x3333_3333_3333_3333);
        assert_eq!(open(!0 << 32), 0, "the mask has 32 bits");
    }

    #[test]
    fn the_state_goes_into_words_and_back() {
        let mut gxf = Gxf {
            guarded: true,
            sprr_config: 1,
            gxf_config: 1,
            ..Gxf::default()
        };
        gxf.perm = [1, 2, 3, 4];
        gxf.banks[1].far = 0xfa;
        gxf.sp_aside = [7, 8];
        gxf.mask = [9, 10, 11, 12];
        let words = gxf.words();
        assert_eq!(words.len(), WORDS);
        assert_eq!(Gxf::of_words(&words), Some(gxf));
        assert_eq!(Gxf::of_words(&words[1..]), None);
        // A state saved before the masks were part of it: masks of 0.
        gxf.mask = [0; 4];
        assert_eq!(Gxf::of_words(&words[..WORDS_BEFORE_MASKS]), Some(gxf));
    }

    /// G1455 (phase macos-m1, card #3258): a guarded level returns to EL0,
    /// which runs guarded with the GL bits of its own register, and an
    /// exception from there comes back through the guarded bank.
    #[test]
    fn a_guarded_el0_has_the_guarded_rights_and_traps_to_its_guarded_level() {
        use crate::exception::{Cause, Exception, Interrupt, enter, exception_return};
        use crate::sysreg::{APPLE_M1_ICESTORM, HCR_E2H, HCR_TGE, reg};
        let mut state = State::reset_at_el2(0x1000, &APPLE_M1_ICESTORM);
        state.system.regs[reg::HCR_EL2] = HCR_E2H | HCR_TGE;
        state.system.regs[reg::ELR_EL2] = 0x2000;
        state.gxf.sprr_config = config::EN;
        state.gxf.gxf_config = GXF_EN;
        state.gxf.enter[1] = 0x8000;
        state.gxf.sp_aside[1] = 0x9000;
        // The index 0 of the EL0 register: nothing for the normal EL0,
        // read and execute for the guarded one (the value 4).
        state.gxf.perm[perm::EL20] = 4;
        assert!(genter(&mut state, 0x1000, 0));
        let level = sprr(&state, true).unwrap();
        assert_eq!((level.guarded, level.user_guarded), (true, false));
        assert_eq!(level.flags(0) >> 3, 0);
        state.gxf.banks[1].vbar = 0x1_0000;
        for (cause, offset) in [
            (Cause::Exception(Exception::SupervisorCall(7)), 0x400),
            (Cause::Interrupt(Interrupt::Irq), 0x480),
        ] {
            state.gxf.banks[1].elr = 0x4_0000;
            state.gxf.banks[1].spsr = 0;
            state.gxf.banks[1].aspsr = 0;
            exception_return(&mut state);
            assert_eq!((state.context.el, state.pc()), (0, 0x4_0000));
            assert!(state.gxf.guarded);
            let el0 = sprr(&state, true).unwrap();
            assert_eq!((el0.guarded, el0.user_guarded), (true, true));
            assert_eq!(el0.flags(0) >> 3, 5);
            assert_ne!(el0.executable(), level.executable());
            enter(&mut state, cause, 0x4_0010);
            assert_eq!((state.context.el, state.gxf.guarded), (2, true));
            assert_eq!(state.pc(), 0x1_0000 + offset);
            assert_eq!(state.sp(), 0x9000, "the stack pointer of GL2");
            let bank = state.gxf.banks[1];
            assert_eq!((bank.spsr & 0xf, bank.aspsr), (0, 1));
            assert_eq!(bank.elr & !7, 0x4_0010);
            assert_eq!(
                state.system.regs[reg::ELR_EL2],
                0x2000,
                "not the normal bank"
            );
        }
    }
}
