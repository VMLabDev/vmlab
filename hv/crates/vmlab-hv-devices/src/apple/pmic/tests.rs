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

/// Card #2755 (MC6t): the registers that `info-rtc` of the tree of macOS
/// names read the counter, the lowest byte first. Card #3109: they count
/// twice as fast as the SMC's, and half of them with the offset is the
/// host's time, as the clock of macOS has it.
#[test]
fn the_counter_registers_read_the_rtc_counter_and_drop_a_write() {
    let (clock, now) = clock(NOW);
    let mut pmic = Pmic::new("apple/pmic", clock);
    let counter = pmic.bus_counter();
    let bytes = pmic.bus_read(RTC_COUNTER, RTC_BYTES);
    assert_eq!(bytes, counter.to_le_bytes()[..RTC_BYTES]);
    let mut sum = [0u8; 8];
    sum[..RTC_BYTES].copy_from_slice(&bytes);
    let offset = pmic.bus_read(RTC_OFFSET, RTC_BYTES);
    let mut wide = [0u8; 8];
    wide[..RTC_BYTES].copy_from_slice(&offset);
    let time = (u64::from_le_bytes(sum) >> 1).wrapping_add(u64::from_le_bytes(wide));
    assert_eq!(time >> RTC_SEC_SHIFT, NOW.as_secs());
    assert_eq!(counter >> 1, pmic.rtc_counter());
    // A write of the counter is dropped: it goes on with the host.
    pmic.bus_write(RTC_COUNTER, &[0xff; RTC_BYTES]);
    *now.lock().unwrap() = NOW + Duration::from_secs(2);
    assert_eq!(
        pmic.bus_read(RTC_COUNTER, RTC_BYTES),
        (counter + (2 << BUS_SEC_SHIFT)).to_le_bytes()[..RTC_BYTES]
    );
    assert_eq!(pmic.read(RTC_COUNTER, RTC_BYTES), vec![0; RTC_BYTES]);
}

/// A driver that reads the counter byte by byte from the lowest gets the
/// bytes of one value, though the host's time moves between the reads.
#[test]
fn the_bytes_of_the_counter_read_one_after_the_other_are_of_one_value() {
    let (clock, now) = clock(NOW);
    let mut pmic = Pmic::new("apple/pmic", clock);
    let counter = pmic.bus_counter();
    let mut bytes = Vec::new();
    for n in 0..RTC_BYTES as u16 {
        bytes.extend(pmic.bus_read(RTC_COUNTER + n, 1));
        // 3 seconds: the third byte of the counter changes by 1 each
        // second, so a byte taken now would differ.
        *now.lock().unwrap() += Duration::from_secs(3);
    }
    assert_eq!(bytes, counter.to_le_bytes()[..RTC_BYTES]);
    // The next read of the first register takes the counter anew, also in
    // a read that begins below it.
    let block = pmic.bus_read(RTC_ALARM_CTRL, 8);
    assert_eq!(
        block[2..],
        (counter + (18 << BUS_SEC_SHIFT)).to_le_bytes()[..RTC_BYTES]
    );
}

/// Card #3105: the alarm counts whole seconds of the counter, without the
/// offset. It fires once, when it is on and its second has come. A write of 1
/// clears its event. The next alarm fires whether the guest cleared the event
/// or not: the trace of the 13.5 kernel has the write of the next alarm and of
/// the control with the event's bit 0, and none that clears it.
#[test]
fn each_alarm_fires_once_at_its_second() {
    let (clock, time) = clock(NOW);
    let mut pmic = Pmic::new("apple/pmic", clock);
    let second = (pmic.rtc_counter() >> RTC_SEC_SHIFT) as u32 + 10;
    pmic.bus_write(RTC_ALARM, &second.to_le_bytes());
    *time.lock().unwrap() = NOW + Duration::from_secs(20);
    assert!(!pmic.alarm_fires(), "it is off");
    *time.lock().unwrap() = NOW;
    pmic.bus_write(RTC_ALARM_CTRL, &[RTC_ALARM_ENABLE | 1]);
    assert!(!pmic.alarm_fires(), "ten seconds early");
    *time.lock().unwrap() = NOW + Duration::from_secs(10);
    assert!(pmic.alarm_fires());
    assert!(!pmic.alarm_fires(), "once");
    let fired = RTC_ALARM_ENABLE | RTC_ALARM_FIRED | 1;
    assert_eq!(pmic.bus_read(RTC_ALARM_CTRL, 1), vec![fired]);
    pmic.bus_write(RTC_ALARM_CTRL, &[RTC_ALARM_ENABLE | 1]);
    assert_eq!(pmic.bus_read(RTC_ALARM_CTRL, 1), vec![fired]);
    pmic.bus_write(RTC_ALARM_CTRL, &[fired]);
    assert_eq!(pmic.bus_read(RTC_ALARM_CTRL, 1), vec![RTC_ALARM_ENABLE | 1]);
    assert!(!pmic.alarm_fires(), "the same alarm");
    for after in [20, 30] {
        let next = second - 10 + after;
        pmic.bus_write(RTC_ALARM, &next.to_le_bytes());
        pmic.bus_write(RTC_ALARM_CTRL, &[RTC_ALARM_ENABLE | 1]);
        assert!(!pmic.alarm_fires(), "too early");
        *time.lock().unwrap() = NOW + Duration::from_secs(after.into());
        assert!(pmic.alarm_fires(), "after {after} s");
        assert!(!pmic.alarm_fires(), "once");
    }
}

/// Card #3105, stop G681: an alarm at a second that is over by the counter
/// matches no second that comes, so it never fires.
#[test]
fn an_alarm_that_is_set_in_the_past_does_not_fire() {
    let (clock, time) = clock(NOW);
    let mut pmic = Pmic::new("apple/pmic", clock);
    let second = (pmic.rtc_counter() >> RTC_SEC_SHIFT) as u32 - 1;
    pmic.bus_write(RTC_ALARM, &second.to_le_bytes());
    pmic.bus_write(RTC_ALARM_CTRL, &[RTC_ALARM_ENABLE | 1]);
    assert!(!pmic.alarm_fires());
    *time.lock().unwrap() = NOW + Duration::from_secs(3600);
    assert!(!pmic.alarm_fires());
}

/// Card #3118: an alarm whose second passes while the machine is awake has
/// its event and wakes no later sleep. One that passes while the guest goes
/// to sleep still wakes it.
#[test]
fn an_alarm_that_passes_in_a_machine_that_is_awake_wakes_no_later_sleep() {
    let (clock, time) = clock(NOW);
    let mut pmic = Pmic::new("apple/pmic", clock);
    let second = (pmic.rtc_counter() >> RTC_SEC_SHIFT) as u32 + 10;
    pmic.bus_write(RTC_ALARM, &second.to_le_bytes());
    pmic.bus_write(RTC_ALARM_CTRL, &[RTC_ALARM_ENABLE | 1]);
    pmic.alarm_passes();
    *time.lock().unwrap() = NOW + Duration::from_secs(11);
    pmic.alarm_passes();
    assert_eq!(
        pmic.bus_read(RTC_ALARM_CTRL, 1),
        vec![RTC_ALARM_ENABLE | 1],
        "a second late: the guest may be on its way down"
    );
    let saved = pmic.save_state().unwrap();
    assert!(pmic.alarm_fires());
    pmic.restore_state(&saved).unwrap();
    *time.lock().unwrap() = NOW + Duration::from_secs(10 + ALARM_KEPT_SECONDS);
    pmic.alarm_passes();
    let event = RTC_ALARM_ENABLE | RTC_ALARM_FIRED | 1;
    assert_eq!(pmic.bus_read(RTC_ALARM_CTRL, 1), vec![event]);
    assert!(!pmic.alarm_fires(), "the next sleep goes on");
    let next = second + 20;
    pmic.bus_write(RTC_ALARM, &next.to_le_bytes());
    pmic.bus_write(RTC_ALARM_CTRL, &[RTC_ALARM_ENABLE | 1]);
    *time.lock().unwrap() = NOW + Duration::from_secs(30);
    assert!(pmic.alarm_fires(), "the next alarm wakes it");
}

/// Card #3118: `rtc-macsmc.c` writes 1 to the interrupt mask to keep the
/// alarm quiet, and 0 when it sets one.
#[test]
fn a_masked_alarm_has_its_event_and_wakes_nothing() {
    for masked in [false, true] {
        let (clock, time) = clock(NOW);
        let mut pmic = Pmic::new("apple/pmic", clock);
        let second = (pmic.rtc_counter() >> RTC_SEC_SHIFT) as u32 + 10;
        pmic.bus_write(RTC_ALARM, &second.to_le_bytes());
        pmic.bus_write(RTC_IRQ_MASK, &[u8::from(masked)]);
        pmic.bus_write(RTC_ALARM_CTRL, &[RTC_ALARM_ENABLE | 1]);
        *time.lock().unwrap() = NOW + Duration::from_secs(10);
        assert_eq!(pmic.alarm_fires(), !masked);
        let event = RTC_ALARM_ENABLE | RTC_ALARM_FIRED | 1;
        assert_eq!(pmic.bus_read(RTC_ALARM_CTRL, 1), vec![event]);
    }
}

#[test]
fn the_alarm_registers_and_the_offset_keep_what_the_bus_writes() {
    let (clock, _) = clock(NOW);
    let mut pmic = Pmic::new("apple/pmic", clock);
    assert_eq!(pmic.rtc_alarm(), (false, [0; RTC_ALARM_BYTES]));
    pmic.bus_write(RTC_ALARM, &[1, 2, 3, 4]);
    pmic.bus_write(RTC_ALARM_CTRL, &[RTC_ALARM_ENABLE | 1]);
    pmic.bus_write(RTC_ALARM_EVENT, &[0x01]);
    pmic.bus_write(RTC_IRQ_MASK, &[0x01]);
    assert_eq!(pmic.rtc_alarm(), (true, [1, 2, 3, 4]));
    assert_eq!(pmic.bus_read(RTC_ALARM_CTRL, 1), vec![RTC_ALARM_ENABLE | 1]);
    assert_eq!(pmic.bus_read(RTC_ALARM, 4), vec![1, 2, 3, 4]);
    assert_eq!(pmic.bus_read(RTC_ALARM_EVENT, 1), vec![1]);
    assert_eq!(pmic.bus_read(RTC_IRQ_MASK, 1), vec![1]);
    // The offset: a guest sets its clock an hour back, and a snapshot and
    // a reset keep it.
    let target = NOW.as_secs() - 3600;
    let offset = (target << RTC_SEC_SHIFT).wrapping_sub(pmic.rtc_counter()) & ((1 << 48) - 1);
    pmic.bus_write(RTC_OFFSET, &offset.to_le_bytes()[..RTC_BYTES]);
    assert_eq!(pmic.rtc_seconds(), target as i64);
    let saved = pmic.save_state().unwrap();
    pmic.reset().unwrap();
    assert_eq!(pmic.rtc_offset(), offset);
    let (clock, _) = self::clock(NOW);
    let mut restored = Pmic::new("apple/pmic", clock);
    restored.restore_state(&saved).unwrap();
    assert_eq!(restored.rtc_offset(), offset);
    assert_eq!(restored.rtc_alarm(), (true, [1, 2, 3, 4]));
}

/// A register that no text and no property of the tree names reads 0 and
/// drops a write, and the areas that the tree names keep their bytes.
#[test]
fn a_register_with_no_description_reads_zero_and_drops_a_write() {
    let (clock, _) = clock(NOW);
    let mut pmic = Pmic::new("apple/pmic", clock);
    for address in [
        0x0020u16, 0x9eff, 0x9f10, 0xb000, 0xd00d, 0xd00f, 0xd106, 0xd204,
    ] {
        assert!(!described(address), "{address:#x}");
        pmic.bus_write(address, &[0xa5]);
        assert_eq!(pmic.bus_read(address, 1), vec![0], "{address:#x}");
        assert_eq!(pmic.register(address), 0, "{address:#x}");
    }
    for address in [
        LEG_SCRPAD,
        BOOT_STAGE,
        SHUTDOWN_FLAG,
        SCRPAD,
        FAULT_SHADOW,
        SOCD + 0x3ff,
        SCRPAD + SCRPAD_SIZE - 1,
        PM_SETTING,
        FAULT_LOG + 3,
    ] {
        assert!(described(address), "{address:#x}");
        pmic.bus_write(address, &[0xa5]);
        assert_eq!(pmic.bus_read(address, 1), vec![0xa5], "{address:#x}");
    }
    // A read across the end of an area: the bytes inside it, then 0.
    pmic.bus_write(RTC_OFFSET, &[1, 2, 3, 4, 5, 6, 7, 8]);
    assert_eq!(pmic.bus_read(RTC_OFFSET, 8), vec![1, 2, 3, 4, 5, 6, 0, 0]);
    // More registers than the log's limit change nothing of the answer.
    for address in 0x100..0x100 + 2 * LOG_LIMIT as u16 {
        assert_eq!(pmic.bus_read(address, 1), vec![0]);
    }
}
