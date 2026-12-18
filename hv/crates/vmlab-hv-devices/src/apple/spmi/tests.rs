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
