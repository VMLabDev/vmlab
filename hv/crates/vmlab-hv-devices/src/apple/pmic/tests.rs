//! Unit tests of the PMIC (P3 of phase asahi, N14): its cells as the node
//! `pmic@f` of `t8103.dtsi` places them, the RTC as Linux's
//! `rtc-macsmc.c` reads and sets it, and what a reset and a snapshot keep.

use super::*;
use std::sync::Mutex as StdMutex;

/// A clock that the test sets.
fn clock(at: Duration) -> (Clock, Arc<StdMutex<Duration>>) {
    let now = Arc::new(StdMutex::new(at));
    let read = now.clone();
    (Arc::new(move || *read.lock().unwrap()), now)
}

/// 2026-12-01 00:00:00 UTC and half a second.
const NOW: Duration = Duration::new(1_796_083_200, 500_000_000);

#[test]
fn a_new_pmic_has_the_rtc_offset_that_makes_its_rtc_the_host_clock() {
    let (clock, _) = clock(NOW);
    let pmic = Pmic::new("apple/pmic", clock);
    assert_eq!(pmic.rtc_offset(), RTC_EPOCH << RTC_SEC_SHIFT);
    assert_eq!(
        pmic.rtc_counter(),
        ((NOW.as_secs() - RTC_EPOCH) << RTC_SEC_SHIFT) + (1 << (RTC_SEC_SHIFT - 1))
    );
    assert_eq!(pmic.rtc_seconds(), NOW.as_secs() as i64);
    assert_eq!(pmic.register(BOOT_STAGE), BOOT_STAGE_IBOOT_DONE);
    assert!(!pmic.shutdown_flag());
}

#[test]
fn the_rtc_follows_the_host_and_keeps_an_offset_that_linux_sets() {
    let (clock, now) = clock(NOW);
    let mut pmic = Pmic::new("apple/pmic", clock);
    *now.lock().unwrap() = NOW + Duration::from_secs(90);
    assert_eq!(pmic.rtc_seconds(), NOW.as_secs() as i64 + 90);
    // rtc-macsmc's set_time: the offset such that the set second begins
    // now, written as 6 little-endian bytes. An hour back:
    let target = NOW.as_secs() + 90 - 3600;
    let offset = (target << RTC_SEC_SHIFT).wrapping_sub(pmic.rtc_counter()) & ((1 << 48) - 1);
    pmic.write(RTC_OFFSET, &offset.to_le_bytes()[..RTC_BYTES]);
    assert_eq!(pmic.rtc_seconds(), target as i64);
    *now.lock().unwrap() = NOW + Duration::from_secs(100);
    assert_eq!(pmic.rtc_seconds(), target as i64 + 10);
}

#[test]
fn a_reset_keeps_the_registers_and_writes_the_boot_stage() {
    let (clock, _) = clock(NOW);
    let mut pmic = Pmic::new("apple/pmic", clock);
    // macsmc-reboot at its probe, then at a power-off.
    pmic.write(BOOT_STAGE, &[BOOT_STAGE_KERNEL_STARTED]);
    pmic.write(BOOT_STAGE, &[BOOT_STAGE_SHUTDOWN]);
    pmic.write(SHUTDOWN_FLAG, &[SHUTDOWN_FLAG_BIT]);
    pmic.write(PANIC_COUNT, &[0x21]);
    assert!(pmic.shutdown_flag());
    pmic.reset().unwrap();
    assert_eq!(pmic.register(BOOT_STAGE), BOOT_STAGE_IBOOT_DONE);
    assert!(pmic.shutdown_flag(), "the flag is non-volatile");
    assert_eq!(pmic.read(BOOT_ERROR_COUNT, 2), vec![0x21, 0]);
}

#[test]
fn a_snapshot_keeps_the_registers_and_the_counter_goes_on_with_the_host() {
    let (clock_a, _) = clock(NOW);
    let mut pmic = Pmic::new("apple/pmic", clock_a);
    pmic.write(RTC_OFFSET, &[1, 2, 3, 4, 5, 6]);
    pmic.write(SOCD + 0x3ff, &[0x5a]);
    let saved = pmic.save_state().unwrap();
    let (clock_b, _) = clock(NOW + Duration::from_secs(3600));
    let mut restored = Pmic::new("apple/pmic", clock_b);
    restored.restore_state(&saved).unwrap();
    assert_eq!(restored.read(RTC_OFFSET, 6), vec![1, 2, 3, 4, 5, 6]);
    assert_eq!(restored.register(SOCD + 0x3ff), 0x5a);
    assert_eq!(
        restored.rtc_counter() - pmic.rtc_counter(),
        3600 << RTC_SEC_SHIFT
    );
}
