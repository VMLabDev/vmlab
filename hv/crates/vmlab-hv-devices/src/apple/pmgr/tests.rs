//! Unit tests of the power manager (P3 of phase asahi) against Linux's
//! `pmgr-pwrstate.c` and m1n1's `smp.c` (W4, W2).

use super::*;

#[test]
fn a_power_state_reaches_its_target_at_once_and_starts_active() {
    let mut pmgr = PowerManager::pmgr();
    // ps_sio at 0x1c0 of t8103-pmgr.dtsi, as the boot leaves it: active.
    assert_eq!(pmgr.read_register(0x1c0) & (PS_TARGET | PS_ACTUAL), 0xff);
    // Linux's apple_pmgr_ps_set: the target, then a poll of the actual.
    pmgr.write_register(0x1c0, 1 << 28 | 0x4);
    assert_eq!(pmgr.read_register(0x1c0), 1 << 28 | 0x44, "clock gated");
    pmgr.write_register(0x1c0, PS_WAS_GATED);
    assert_eq!(pmgr.read_register(0x1c0), 0, "power gated, flags read 0");
    pmgr.write_register(0x1c0, 1 << 31 | PS_ACTIVE);
    assert_eq!(
        pmgr.read_register(0x1c0),
        1 << 31 | 0xff,
        "the reset bit is kept"
    );
    let mut mini = PowerManager::mini();
    assert_eq!(mini.read_register(0x58), 0xff);
    assert_eq!(mini.size(), MINI_STATES);
    assert_eq!(pmgr.size(), PMGR_SIZE);
    pmgr.reset().unwrap();
    assert_eq!(pmgr.read_register(0x1c0), 0xff);
    mini.write_register(0x58, 0);
    assert_eq!(mini.read_register(0x58), 0);
}

/// The SEP's own gate (card #2962): the kernel waits until the actual state
/// is 0, and the target stays.
#[test]
fn a_device_gates_its_own_domain_and_the_target_stays() {
    let mut pmgr = PowerManager::pmgr();
    pmgr.set_actual(PS_SEP, false);
    assert_eq!(pmgr.read_register(PS_SEP), 0x0f);
    pmgr.set_actual(PS_SEP, true);
    assert_eq!(pmgr.read_register(PS_SEP), 0xff);
    pmgr.write_register(PS_SEP, 0x4);
    pmgr.set_actual(PS_SEP, false);
    pmgr.set_actual(PS_SEP, true);
    assert_eq!(pmgr.read_register(PS_SEP), 0x44);
}

#[test]
fn the_cpu_start_block_names_the_cores_to_start_once_each() {
    // m1n1's smp_start_cpu for cluster 1, core 2: the system word, then the
    // cluster's start word.
    let mut pmgr = PowerManager::pmgr();
    pmgr.write_register(CPU_START + START_SYSTEM, 1 << (4 + 2));
    assert_eq!(pmgr.take_starts(), 0, "the system word starts nothing");
    pmgr.write_register(CPU_START + START_CLUSTER + 4, 1 << 2);
    pmgr.write_register(CPU_START + START_CLUSTER, 1 << 1);
    assert_eq!(pmgr.take_starts(), 1 << 6 | 1 << 1);
    assert_eq!(pmgr.take_starts(), 0);
    assert_eq!(
        pmgr.read_register(CPU_START + START_SYSTEM),
        1 << 6,
        "the words are stored"
    );
    // The block of pmgr_mini has no CPU start block.
    let mut mini = PowerManager::mini();
    mini.write_register(CPU_START + START_CLUSTER, 1);
    assert_eq!(mini.take_starts(), 0);
}
