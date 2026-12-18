//! Unit tests of the SPMI controller (P3 of phase asahi, N14): commands as
//! Linux's `spmi-apple-controller.c` and the extended register forms of
//! `regmap-spmi` send them, and the replies and status that m1n1's
//! `src/spmi.c` checks.

use super::*;
use crate::apple::pmic::{self, Pmic};
use std::time::Duration;

fn controller() -> (SpmiController, Arc<Mutex<Pmic>>) {
    let pmic = Arc::new(Mutex::new(Pmic::new(
        "apple/pmic",
        Arc::new(|| Duration::from_secs(1_800_000_000)),
    )));
    (SpmiController::new("apple/spmi", pmic.clone()), pmic)
}

/// Linux's `apple_spmi_pack_cmd`.
fn pack(opcode: u8, sid: u8, address: u16, len: usize) -> u32 {
    u32::from(opcode)
        | u32::from(sid) << 8
        | u32::from(address) << 16
        | (len as u32 - 1)
        | CMD_ACTIVE
}

/// Linux's `spmi_read_cmd`: the command, a wait for the receive FIFO, the
/// reply word, then the data.
fn read(
    spmi: &mut SpmiController,
    opcode: u8,
    sid: u8,
    address: u16,
    len: usize,
) -> (u32, Vec<u8>) {
    spmi.write_register(CMD, pack(opcode, sid, address, len));
    assert_eq!(spmi.read_register(STATUS) & STATUS_RX_EMPTY, 0, "a reply");
    let reply = spmi.read_register(REPLY);
    let mut data = Vec::new();
    while data.len() < len {
        data.extend_from_slice(&spmi.read_register(REPLY).to_le_bytes());
    }
    data.truncate(len);
    (reply, data)
}

/// Linux's `spmi_write_cmd`: the command, its data in words, a wait for the
/// receive FIFO and the reply word.
fn write(spmi: &mut SpmiController, opcode: u8, sid: u8, address: u16, bytes: &[u8]) -> u32 {
    spmi.write_register(CMD, pack(opcode, sid, address, bytes.len()));
    for word in bytes.chunks(4) {
        assert_ne!(
            spmi.read_register(STATUS) & STATUS_RX_EMPTY,
            0,
            "no reply before the data"
        );
        let mut value = [0u8; 4];
        value[..word.len()].copy_from_slice(word);
        spmi.write_register(CMD, u32::from_le_bytes(value));
    }
    assert_eq!(spmi.read_register(STATUS) & STATUS_RX_EMPTY, 0, "a reply");
    spmi.read_register(REPLY)
}

#[test]
fn the_status_has_the_fifos_empty_and_counts_the_reply_words() {
    let (mut spmi, _) = controller();
    assert_eq!(
        spmi.read_register(STATUS),
        STATUS_RX_EMPTY | STATUS_TX_EMPTY
    );
    spmi.write_register(CMD, pack(OPC_EXT_READL, pmic::SID, pmic::RTC_OFFSET, 6));
    assert_eq!(spmi.read_register(STATUS), STATUS_TX_EMPTY | (3 << 16));
    assert_eq!(
        spmi.read_register(REPLY) & 0xff,
        u32::from(OPC_EXT_READL | 5)
    );
    spmi.read_register(REPLY);
    spmi.read_register(REPLY);
    assert_eq!(
        spmi.read_register(STATUS),
        STATUS_RX_EMPTY | STATUS_TX_EMPTY
    );
    assert_eq!(spmi.read_register(REPLY), 0, "an empty FIFO reads 0");
}

#[test]
fn a_long_read_takes_the_pmic_cells_with_a_reply_that_m1n1_accepts() {
    let (mut spmi, pmic) = controller();
    let offset = pmic.lock().read(pmic::RTC_OFFSET, 6);
    let (reply, data) = read(&mut spmi, OPC_EXT_READL, pmic::SID, pmic::RTC_OFFSET, 6);
    assert_eq!(data, offset);
    // m1n1: the opcode and the slave come back, and one parity bit for
    // each byte read.
    assert_eq!(reply & 0xff, u32::from(OPC_EXT_READL | 5));
    assert_eq!((reply >> 8) & 0x7f, u32::from(pmic::SID));
    assert_eq!(reply >> 16, 0b11_1111);
    let (_, stage) = read(&mut spmi, OPC_EXT_READL, pmic::SID, pmic::BOOT_STAGE, 1);
    assert_eq!(stage, vec![pmic::BOOT_STAGE_IBOOT_DONE]);
}

#[test]
fn long_and_short_writes_reach_the_pmic_and_are_acknowledged() {
    let (mut spmi, pmic) = controller();
    // macsmc-reboot's boot stage, and nvmem's read-modify-write of the
    // shutdown flag's byte.
    let reply = write(
        &mut spmi,
        OPC_EXT_WRITEL,
        pmic::SID,
        pmic::BOOT_STAGE,
        &[0x30],
    );
    assert_eq!(reply & 0xff, u32::from(OPC_EXT_WRITEL));
    assert_ne!(reply & REPLY_ACK, 0);
    assert_eq!(pmic.lock().register(pmic::BOOT_STAGE), 0x30);
    write(
        &mut spmi,
        OPC_EXT_WRITEL,
        pmic::SID,
        pmic::SHUTDOWN_FLAG,
        &[0x08],
    );
    assert!(pmic.lock().shutdown_flag());
    // Eight bytes in two words, the most of the long form.
    let bytes = [1, 2, 3, 4, 5, 6, 7, 8];
    write(&mut spmi, OPC_EXT_WRITEL, pmic::SID, pmic::SOCD, &bytes);
    assert_eq!(pmic.lock().read(pmic::SOCD, 8), bytes);
    // The short forms for a register below 0x100, sixteen bytes at most.
    let bytes: Vec<u8> = (1..=16).collect();
    write(&mut spmi, OPC_EXT_WRITE, pmic::SID, 0x10, &bytes);
    let (reply, data) = read(&mut spmi, OPC_EXT_READ, pmic::SID, 0x10, 16);
    assert_eq!(data, bytes);
    assert_eq!(reply >> 16, 0xffff);
}

#[test]
fn an_absent_slave_does_not_acknowledge() {
    let (mut spmi, pmic) = controller();
    let reply = write(&mut spmi, OPC_EXT_WRITEL, 3, pmic::BOOT_STAGE, &[0x30]);
    assert_eq!(reply & REPLY_ACK, 0);
    assert_eq!(
        pmic.lock().register(pmic::BOOT_STAGE),
        pmic::BOOT_STAGE_IBOOT_DONE
    );
    spmi.write_register(CMD, pack(OPC_EXT_READL, 3, pmic::BOOT_STAGE, 1));
    assert_eq!(spmi.read_register(REPLY) >> 15, 0, "no parity, no ack");
    // The data word of the read is there all the same (T1), and reads 0.
    assert_eq!((spmi.read_register(STATUS) >> 16) & 0xff, 1);
    assert_eq!(spmi.read_register(REPLY), 0);
    assert_ne!(spmi.read_register(STATUS) & STATUS_RX_EMPTY, 0);
    // m1n1's wakeup is acknowledged by the PMIC.
    spmi.write_register(
        CMD,
        u32::from(OPC_WAKEUP) | u32::from(pmic::SID) << 8 | CMD_ACTIVE,
    );
    assert_ne!(spmi.read_register(REPLY) & REPLY_ACK, 0);
}

#[test]
fn a_snapshot_keeps_a_command_that_waits_for_its_data_and_a_reset_drops_it() {
    let (mut spmi, pmic) = controller();
    spmi.write_register(CMD, pack(OPC_EXT_WRITEL, pmic::SID, pmic::SOCD, 8));
    spmi.write_register(CMD, 0x0403_0201);
    let saved = spmi.save_state().unwrap();
    let (mut restored, restored_pmic) = controller();
    restored.restore_state(&saved).unwrap();
    restored.write_register(CMD, 0x0807_0605);
    assert_ne!(restored.read_register(REPLY) & REPLY_ACK, 0);
    assert_eq!(
        restored_pmic.lock().read(pmic::SOCD, 8),
        [1, 2, 3, 4, 5, 6, 7, 8]
    );
    spmi.reset().unwrap();
    spmi.write_register(CMD, pack(OPC_EXT_READL, pmic::SID, pmic::SOCD, 1));
    assert_eq!(spmi.read_register(REPLY) & 0xff, u32::from(OPC_EXT_READL));
    assert_eq!(
        pmic.lock().register(pmic::SOCD),
        0,
        "the half write was dropped"
    );
}

#[test]
fn the_receive_fifo_holds_its_depth_and_drops_what_does_not_fit_whole() {
    let (mut spmi, pmic) = controller();
    // A read of 8 bytes is a reply of 3 words: 21 fit in 64, the 22nd not.
    for _ in 0..22 {
        spmi.write_register(CMD, pack(OPC_EXT_READL, pmic::SID, pmic::RTC_OFFSET, 8));
    }
    assert_eq!((spmi.read_register(STATUS) >> 16) & 0xff, 63);
    // A write still runs when its reply is dropped; one word fits.
    spmi.write_register(CMD, pack(OPC_EXT_WRITEL, pmic::SID, pmic::SOCD, 1));
    spmi.write_register(CMD, 0x5a);
    assert_eq!(pmic.lock().register(pmic::SOCD), 0x5a);
    assert_eq!((spmi.read_register(STATUS) >> 16) & 0xff, RX_DEPTH as u32);
    spmi.write_register(CMD, pack(OPC_EXT_WRITEL, pmic::SID, pmic::SOCD, 1));
    spmi.write_register(CMD, 0x5b);
    assert_eq!(pmic.lock().register(pmic::SOCD), 0x5b);
    assert_eq!((spmi.read_register(STATUS) >> 16) & 0xff, RX_DEPTH as u32);
    // The replies in the FIFO are whole: the first word is a reply word.
    assert_eq!(
        spmi.read_register(REPLY) & 0xff,
        u32::from(OPC_EXT_READL | 7)
    );
    // A snapshot keeps at most the depth.
    let saved = spmi.save_state().unwrap();
    let (mut restored, _) = controller();
    restored.restore_state(&saved).unwrap();
    assert_eq!((restored.read_register(STATUS) >> 16) & 0xff, 63);
}

// Card #2738 (phase macos-m1, MC6p): the interrupt areas, the action
// register, the basic register forms and a controller with no slave, on
// made-up commands.

use std::sync::atomic::{AtomicBool, Ordering};

/// An interrupt line that keeps its level.
#[derive(Default)]
struct Line(AtomicBool);

impl IrqLine for Line {
    fn set_level(&self, high: bool) {
        self.0.store(high, Ordering::SeqCst);
    }
}

fn with_line(mut spmi: SpmiController) -> (SpmiController, Arc<Line>) {
    let line = Arc::new(Line::default());
    spmi.set_irq(line.clone());
    (spmi, line)
}

const CONTROLLER_MASK: u64 = IRQ_MASK + 4 * CONTROLLER_WORD as u64;
const CONTROLLER_FLAG: u64 = IRQ_FLAG + 4 * CONTROLLER_WORD as u64;

#[test]
fn a_controller_with_no_slave_answers_a_read_with_no_parity_and_its_data_words() {
    let (mut spmi, line) = with_line(SpmiController::without_slaves("apple/spmi"));
    assert_eq!(
        spmi.read_register(STATUS),
        STATUS_RX_EMPTY | STATUS_TX_EMPTY
    );
    // A made-up read of 6 bytes from slave 0xf: a reply word and two data
    // words, with no parity bit and no acknowledge.
    let (reply, data) = read(&mut spmi, OPC_EXT_READL, 0xf, 0x1234, 6);
    assert_eq!(reply, u32::from(OPC_EXT_READL | 5) | 0xf << 8);
    assert_eq!(data, [0; 6]);
    assert_ne!(spmi.read_register(STATUS) & STATUS_RX_EMPTY, 0);
    // Both read failure lines and the notify line triggered. All lines
    // are masked at reset: the AIC line is low.
    assert_eq!(
        spmi.read_register(CONTROLLER_FLAG),
        IRQ_NOTIFY | IRQ_READ_FAIL_1 | IRQ_READ_FAIL_2
    );
    assert!(!line.0.load(Ordering::SeqCst));
    // Unmasking one of them raises the line, and a write of 1 to each
    // flag lowers it.
    spmi.write_register(CONTROLLER_MASK, IRQ_READ_FAIL_1);
    assert_eq!(spmi.read_register(CONTROLLER_MASK), IRQ_READ_FAIL_1);
    assert!(line.0.load(Ordering::SeqCst));
    spmi.write_register(CONTROLLER_FLAG, IRQ_NOTIFY);
    assert!(line.0.load(Ordering::SeqCst), "another flag");
    spmi.write_register(CONTROLLER_FLAG, IRQ_READ_FAIL_1);
    assert!(!line.0.load(Ordering::SeqCst));
    assert_eq!(spmi.read_register(CONTROLLER_FLAG), IRQ_READ_FAIL_2);
}

#[test]
fn a_command_that_no_slave_acknowledges_triggers_the_ack_failure_line() {
    let (mut spmi, line) = with_line(SpmiController::without_slaves("apple/spmi"));
    spmi.write_register(CONTROLLER_MASK, IRQ_ACK_FAIL);
    let reply = write(&mut spmi, OPC_EXT_WRITEL, 0xc, 0x4321, &[1, 2, 3]);
    assert_eq!(reply, u32::from(OPC_EXT_WRITEL | 2) | 0xc << 8);
    assert_eq!(
        spmi.read_register(CONTROLLER_FLAG),
        IRQ_NOTIFY | IRQ_ACK_FAIL
    );
    assert!(line.0.load(Ordering::SeqCst));
    spmi.write_register(CONTROLLER_FLAG, u32::MAX);
    assert!(!line.0.load(Ordering::SeqCst));
    // A wakeup with no notify bit: the failure line alone.
    spmi.write_register(CMD, u32::from(OPC_WAKEUP) | 0xc << 8);
    assert_eq!(spmi.read_register(REPLY) & REPLY_ACK, 0);
    assert_eq!(spmi.read_register(CONTROLLER_FLAG), IRQ_ACK_FAIL);
}

#[test]
fn the_notify_line_triggers_for_a_command_with_the_notify_bit_only() {
    let (spmi, pmic) = controller();
    let (mut spmi, line) = with_line(spmi);
    spmi.write_register(CONTROLLER_MASK, IRQ_NOTIFY);
    // No notify bit: the reply is there, the line is not.
    spmi.write_register(
        CMD,
        u32::from(OPC_EXT_READL) | u32::from(pmic::SID) << 8 | u32::from(pmic::SOCD) << 16,
    );
    assert_eq!((spmi.read_register(STATUS) >> 16) & 0xff, 2);
    assert_eq!(spmi.read_register(CONTROLLER_FLAG), 0);
    assert!(!line.0.load(Ordering::SeqCst));
    // With it: the line is high until the flag is cleared, whatever is
    // read from the FIFO.
    spmi.write_register(CMD, pack(OPC_EXT_READL, pmic::SID, pmic::SOCD, 1));
    assert_eq!(spmi.read_register(CONTROLLER_FLAG), IRQ_NOTIFY);
    assert!(line.0.load(Ordering::SeqCst));
    for _ in 0..4 {
        spmi.read_register(REPLY);
    }
    assert!(line.0.load(Ordering::SeqCst));
    spmi.write_register(CONTROLLER_FLAG, IRQ_NOTIFY);
    assert!(!line.0.load(Ordering::SeqCst));
    // A slave that answers triggers no failure line.
    write(&mut spmi, OPC_EXT_WRITEL, pmic::SID, pmic::SOCD, &[7]);
    assert_eq!(spmi.read_register(CONTROLLER_FLAG), IRQ_NOTIFY);
    assert_eq!(pmic.lock().register(pmic::SOCD), 7);
}

#[test]
fn the_words_of_the_bus_lines_keep_their_mask_and_no_participant_triggers_one() {
    let (mut spmi, line) = with_line(SpmiController::without_slaves("apple/spmi"));
    for word in 0..CONTROLLER_WORD as u64 {
        spmi.write_register(IRQ_MASK + 4 * word, 0x8000_0001 + word as u32);
    }
    for word in 0..CONTROLLER_WORD as u64 {
        assert_eq!(
            spmi.read_register(IRQ_MASK + 4 * word),
            0x8000_0001 + word as u32
        );
        assert_eq!(spmi.read_register(IRQ_FLAG + 4 * word), 0);
    }
    assert!(!line.0.load(Ordering::SeqCst));
    // The words after the controller's are no register of the model.
    spmi.write_register(CONTROLLER_MASK + 4, u32::MAX);
    assert_eq!(spmi.read_register(CONTROLLER_MASK + 4), 0);
    assert_eq!(spmi.read_register(CONTROLLER_FLAG + 4), 0);
    assert_eq!(spmi.read_register(0xa0), 0);
}

#[test]
fn a_read_of_the_empty_reply_register_triggers_the_fail_line_until_a_reset() {
    let (mut spmi, line) = with_line(SpmiController::without_slaves("apple/spmi"));
    spmi.write_register(CONTROLLER_MASK, IRQ_FAIL);
    assert_eq!(spmi.read_register(REPLY), 0);
    assert_eq!(spmi.read_register(CONTROLLER_FLAG), IRQ_FAIL);
    assert!(line.0.load(Ordering::SeqCst));
    // A write of 1 does not clear it.
    spmi.write_register(CONTROLLER_FLAG, u32::MAX);
    assert_eq!(spmi.read_register(CONTROLLER_FLAG), IRQ_FAIL);
    assert!(line.0.load(Ordering::SeqCst));
    spmi.reset().unwrap();
    assert_eq!(spmi.read_register(CONTROLLER_FLAG), 0);
    assert_eq!(spmi.read_register(CONTROLLER_MASK), 0);
    assert!(!line.0.load(Ordering::SeqCst));
}

#[test]
fn the_action_register_clears_the_fifos_and_a_command_that_waits_for_its_data() {
    let (mut spmi, pmic) = controller();
    spmi.write_register(CMD, pack(OPC_EXT_READL, pmic::SID, pmic::RTC_OFFSET, 6));
    spmi.write_register(CMD, pack(OPC_EXT_WRITEL, pmic::SID, pmic::SOCD, 8));
    spmi.write_register(CMD, 0x0403_0201);
    assert_eq!((spmi.read_register(STATUS) >> 16) & 0xff, 3);
    spmi.write_register(ACTION1, ACTION1_CLEAR_FIFOS);
    assert_eq!(
        spmi.read_register(STATUS),
        STATUS_RX_EMPTY | STATUS_TX_EMPTY
    );
    assert_eq!(spmi.read_register(ACTION1), 0);
    // The next word is a command, not the rest of the write's data.
    spmi.write_register(CMD, pack(OPC_EXT_READL, pmic::SID, pmic::SOCD, 1));
    assert_eq!(
        spmi.read_register(REPLY) & 0xff,
        u32::from(OPC_EXT_READL),
        "a reply of the read"
    );
    assert_eq!(pmic.lock().register(pmic::SOCD), 0);
    // The flags stay: the action clears the FIFOs only.
    assert_eq!(spmi.read_register(CONTROLLER_FLAG), IRQ_NOTIFY);
}

#[test]
fn the_basic_forms_take_the_register_and_the_value_from_the_parameter() {
    let (mut spmi, pmic) = controller();
    let basic = |opcode: u8, parameter: u16| {
        u32::from(opcode) | u32::from(pmic::SID) << 8 | CMD_NOTIFY | u32::from(parameter) << 16
    };
    // A register write of 0x5a to register 0x1e: no data word follows, and
    // the reply has the register in the opcode.
    spmi.write_register(CMD, basic(OPC_WRITE, 0x5a1e));
    assert_eq!(
        spmi.read_register(REPLY),
        u32::from(OPC_WRITE | 0x1e) | u32::from(pmic::SID) << 8 | REPLY_ACK
    );
    assert_eq!(pmic.lock().register(0x1e), 0x5a);
    // The opcode's own low bits do not count.
    spmi.write_register(CMD, basic(OPC_READ | 0x03, 0x001e));
    assert_eq!(
        spmi.read_register(REPLY),
        u32::from(OPC_READ | 0x1e) | u32::from(pmic::SID) << 8 | 1 << 16
    );
    assert_eq!(spmi.read_register(REPLY), 0x5a);
    // The zero write: 7 bits to register 0.
    spmi.write_register(CMD, basic(OPC_ZERO_WRITE, 0x7b00));
    assert_eq!(
        spmi.read_register(REPLY),
        u32::from(OPC_ZERO_WRITE | 0x7b) | u32::from(pmic::SID) << 8 | REPLY_ACK
    );
    assert_eq!(pmic.lock().register(0), 0x7b);
    assert_ne!(spmi.read_register(STATUS) & STATUS_RX_EMPTY, 0);
}

#[test]
fn the_status_says_when_the_receive_fifo_is_full() {
    let (mut spmi, _) = controller();
    // 21 replies of 3 words and one of 1 word: 64 words.
    for _ in 0..21 {
        spmi.write_register(CMD, pack(OPC_EXT_READL, pmic::SID, pmic::RTC_OFFSET, 8));
    }
    assert_eq!(spmi.read_register(STATUS) & STATUS_RX_FULL, 0);
    spmi.write_register(
        CMD,
        u32::from(OPC_WAKEUP) | u32::from(pmic::SID) << 8 | CMD_NOTIFY,
    );
    assert_eq!(
        spmi.read_register(STATUS),
        STATUS_RX_FULL | STATUS_TX_EMPTY | (RX_DEPTH as u32) << 16
    );
    spmi.read_register(REPLY);
    assert_eq!(spmi.read_register(STATUS) & STATUS_RX_FULL, 0);
}

#[test]
fn a_snapshot_keeps_the_interrupt_areas_and_one_from_before_them_restores() {
    let (mut spmi, _) = with_line(SpmiController::without_slaves("apple/spmi"));
    spmi.write_register(IRQ_MASK + 4, 0x10);
    spmi.write_register(CONTROLLER_MASK, IRQ_ACK_FAIL);
    spmi.write_register(CMD, u32::from(OPC_SLEEP) | 0x3 << 8);
    let saved = spmi.save_state().unwrap();
    let (mut restored, line) = with_line(SpmiController::without_slaves("apple/spmi"));
    restored.restore_state(&saved).unwrap();
    assert_eq!(restored.read_register(IRQ_MASK + 4), 0x10);
    assert_eq!(restored.read_register(CONTROLLER_MASK), IRQ_ACK_FAIL);
    assert_eq!(restored.read_register(CONTROLLER_FLAG), IRQ_ACK_FAIL);
    assert!(line.0.load(Ordering::SeqCst), "the line follows the state");
    assert_eq!((restored.read_register(STATUS) >> 16) & 0xff, 1);
    // The state of a snapshot from before card #2738 has no interrupt
    // areas: every line masked, none triggered.
    restored
        .restore_state(br#"{"pending":null,"rx":[5]}"#)
        .unwrap();
    assert_eq!(restored.read_register(CONTROLLER_MASK), 0);
    assert_eq!(restored.read_register(CONTROLLER_FLAG), 0);
    assert!(!line.0.load(Ordering::SeqCst));
    assert_eq!(restored.read_register(REPLY), 5);
}

/// Card #2778 (MC6z): the lines of the controller are where the ADT of the
/// M1 names them: from line 192 of the controller's own domain, so in the
/// seventh word of each area (mask +0x38, flag +0x78), not in the ninth of
/// the later generations. A made-up command with the notify bit raises the
/// AIC line through that word, and the ninth word is no register.
#[test]
fn the_lines_of_the_controller_are_in_the_word_that_the_tree_of_the_m1_names() {
    assert_eq!(CONTROLLER_LINE, 192);
    assert_eq!(CONTROLLER_MASK, 0x38);
    assert_eq!(CONTROLLER_FLAG, 0x78);
    let (spmi, _) = controller();
    let (mut spmi, line) = with_line(spmi);
    // The ninth word, where a later generation has the lines.
    spmi.write_register(0x40, IRQ_NOTIFY);
    assert_eq!(spmi.read_register(0x40), 0);
    spmi.write_register(0x38, IRQ_NOTIFY);
    spmi.write_register(CMD, pack(OPC_EXT_READL, pmic::SID, pmic::SOCD, 1));
    assert_eq!(spmi.read_register(0x78), IRQ_NOTIFY);
    assert_eq!(spmi.read_register(0x80), 0);
    assert!(line.0.load(Ordering::SeqCst));
    spmi.write_register(0x78, IRQ_NOTIFY);
    assert!(!line.0.load(Ordering::SeqCst));
    // A snapshot from before this card, with the notify line unmasked and
    // triggered in the ninth word: the words past the controller's are
    // dropped, and the line is low.
    spmi.restore_state(
        br#"{"pending":null,"rx":[],"mask":[0,0,0,0,0,0,0,0,1],"flag":[0,0,0,0,0,0,0,0,1]}"#,
    )
    .unwrap();
    assert!(!line.0.load(Ordering::SeqCst));
    assert_eq!(spmi.read_register(0x38), 0);
    assert_eq!(spmi.read_register(0x78), 0);
}

/// Card #2755 (MC6t): the PMU's RTC on made-up commands. The counter at
/// the registers that the tree of macOS names (`info-rtc`) and the offset
/// (`info-clock_offset`) are the time of the controller's clock, a write
/// of the offset is kept and moves the time, and a write of the counter is
/// acknowledged and dropped.
#[test]
fn the_pmu_gives_the_rtc_counter_and_keeps_the_offset_on_made_up_commands() {
    let (mut spmi, pmic) = controller();
    let word = |bytes: &[u8]| {
        let mut wide = [0u8; 8];
        wide[..bytes.len()].copy_from_slice(bytes);
        u64::from_le_bytes(wide)
    };
    let mask = (1u64 << 48) - 1;
    // One extended read of the 6 registers, with a parity bit for each.
    let (reply, counter) = read(&mut spmi, OPC_EXT_READL, pmic::SID, pmic::RTC_COUNTER, 6);
    assert_eq!(reply >> 16, 0b11_1111);
    assert_eq!(word(&counter), pmic.lock().rtc_counter());
    let (_, offset) = read(&mut spmi, OPC_EXT_READL, pmic::SID, pmic::RTC_OFFSET, 6);
    let seconds = |counter: &[u8], offset: &[u8]| {
        ((word(counter).wrapping_add(word(offset))) & mask) >> pmic::RTC_SEC_SHIFT
    };
    assert_eq!(seconds(&counter, &offset), 1_800_000_000);
    // The same bytes one register at a time, by the extended read of one
    // byte.
    let bytes: Vec<u8> = (0..6)
        .flat_map(|n| read(&mut spmi, OPC_EXT_READ, pmic::SID, pmic::RTC_COUNTER + n, 1).1)
        .collect();
    assert_eq!(bytes, counter);
    // The guest sets its clock a day forward: the offset, 6 bytes in two
    // words of data.
    let ahead = (word(&offset) + (86_400 << pmic::RTC_SEC_SHIFT)) & mask;
    let reply = write(
        &mut spmi,
        OPC_EXT_WRITEL,
        pmic::SID,
        pmic::RTC_OFFSET,
        &ahead.to_le_bytes()[..6],
    );
    assert_ne!(reply & REPLY_ACK, 0);
    let (_, kept) = read(&mut spmi, OPC_EXT_READL, pmic::SID, pmic::RTC_OFFSET, 6);
    assert_eq!(word(&kept), ahead);
    assert_eq!(seconds(&counter, &kept), 1_800_086_400);
    assert_eq!(pmic.lock().rtc_seconds(), 1_800_086_400);
    // A write of the counter is acknowledged and changes nothing.
    let reply = write(
        &mut spmi,
        OPC_EXT_WRITEL,
        pmic::SID,
        pmic::RTC_COUNTER,
        &[0xff; 6],
    );
    assert_ne!(reply & REPLY_ACK, 0);
    let (_, after) = read(&mut spmi, OPC_EXT_READL, pmic::SID, pmic::RTC_COUNTER, 6);
    assert_eq!(after, counter);
}

/// The alarm's registers keep what a command writes, and a register of the
/// PMU that no text describes is acknowledged, reads 0 with its parity bit
/// and drops a write.
#[test]
fn the_pmu_keeps_the_alarm_registers_and_answers_zero_where_no_text_describes_one() {
    let (spmi, pmic) = controller();
    let (mut spmi, line) = with_line(spmi);
    let spmi = &mut spmi;
    write(
        spmi,
        OPC_EXT_WRITEL,
        pmic::SID,
        pmic::RTC_ALARM,
        &[9, 8, 7, 6],
    );
    write(
        spmi,
        OPC_EXT_WRITEL,
        pmic::SID,
        pmic::RTC_ALARM_CTRL,
        &[pmic::RTC_ALARM_ENABLE],
    );
    write(spmi, OPC_EXT_WRITEL, pmic::SID, pmic::RTC_IRQ_MASK, &[1]);
    assert_eq!(pmic.lock().rtc_alarm(), (true, [9, 8, 7, 6]));
    let (_, alarm) = read(spmi, OPC_EXT_READL, pmic::SID, pmic::RTC_ALARM, 4);
    assert_eq!(alarm, vec![9, 8, 7, 6]);
    let (_, mask) = read(spmi, OPC_EXT_READL, pmic::SID, pmic::RTC_IRQ_MASK, 1);
    assert_eq!(mask, vec![1]);
    let (_, event) = read(spmi, OPC_EXT_READL, pmic::SID, pmic::RTC_ALARM_EVENT, 1);
    assert_eq!(event, vec![0], "the alarm never fires");
    // A register with no description.
    let reply = write(spmi, OPC_EXT_WRITEL, pmic::SID, 0x1234, &[0x77, 0x88]);
    assert_ne!(reply & REPLY_ACK, 0, "the slave is there");
    let (reply, data) = read(spmi, OPC_EXT_READL, pmic::SID, 0x1234, 2);
    assert_eq!(reply >> 16, 0b11, "a parity bit for each byte");
    assert_eq!(data, vec![0, 0]);
    // No line of the bus's participants triggers, and no failure line of
    // the controller: the commands had the notify bit only.
    for index in 0..IRQ_WORDS {
        let flags = spmi.read_register(IRQ_FLAG + 4 * index as u64);
        assert_eq!(
            flags,
            if index == CONTROLLER_WORD {
                IRQ_NOTIFY
            } else {
                0
            }
        );
    }
    assert!(!line.0.load(Ordering::SeqCst), "every line is masked");
}

/// Card #2778 (MC6z): the second `reg` block of a controller's node is a
/// queue that holds nothing: its status says that both FIFOs are empty, so
/// a guest that takes replies from it while the receive FIFO is not empty
/// stops at once. Every other register reads 0 and a write changes
/// nothing.
#[test]
fn the_second_queue_of_a_controller_says_that_it_is_empty() {
    let mut queue = SecondQueue;
    let mut word = [0u8; 4];
    queue.read(STATUS, &mut word);
    assert_eq!(
        u32::from_le_bytes(word),
        STATUS_RX_EMPTY | STATUS_TX_EMPTY
    );
    // The loop of a guest that drains the queue: no turn.
    let mut turns = 0;
    while queue.read_register(STATUS) & STATUS_RX_EMPTY == 0 && turns < 8 {
        queue.read_register(REPLY);
        turns += 1;
    }
    assert_eq!(turns, 0);
    queue.write(STATUS, &0u32.to_le_bytes());
    queue.write(CMD, &0x1234_5678u32.to_le_bytes());
    assert_eq!(
        queue.read_register(STATUS),
        STATUS_RX_EMPTY | STATUS_TX_EMPTY
    );
    for offset in [CMD, REPLY, IRQ_MASK, ACTION1, QUEUE2_SIZE - 4] {
        assert_eq!(queue.read_register(offset), 0, "{offset:#x}");
    }
    // A read of one byte of the status takes that byte.
    let mut byte = [0u8; 1];
    queue.read(STATUS + 3, &mut byte);
    assert_eq!(byte[0], (STATUS_RX_EMPTY >> 24) as u8);
}
