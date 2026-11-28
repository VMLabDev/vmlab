//! The QEMU qtest oracle for the SD host controller and the SD card (phase
//! raspi RO1 for RC2; `docs/hwref/raspi4b-sd-oracle.json`, recorded by
//! `scripts/raspi-sd-oracle.py` from QEMU 11.1.3's `raspi4b`). QEMU's card
//! is on its `generic-sdhci` at 0xfe30_0000, the same model and the same
//! capabilities as its EMMC2, which has no card: the replay puts our
//! controller there, with a card on an image of the same size and bytes.
//! Every read of a register is compared, the buffer data port included.
//!
//! QEMU picks a random relative card address; the step `rca` names it, and
//! the replay puts ours in its place in arguments and responses.
//!
//! What may differ is in `ALLOWED`, each with its reason.

use std::sync::Arc;

use super::card::tests::image;
use super::card::{RCA, SdCard};
use super::sdhci::Sdhci;
use crate::qtest_oracle::Comparison;
use crate::{BusDevice, GuestMemory, IrqLine};

const ORACLE: &str = include_str!("../../../../docs/hwref/raspi4b-sd-oracle.json");

const BASE: u64 = 0xfe30_0000;

/// The reads where our answer is not QEMU's: the run (`*` for every run),
/// the note of the section, the offset, the first occurrence of a read of
/// that offset in the section that may differ, and why.
const ALLOWED: &[(&str, &str, u64, usize, &str)] = &[
    (
        "registers",
        "reset values",
        0x40,
        0,
        "the capabilities add SDMA (bit 22) and ADMA2 (bit 19), which the \
         EMMC2 has and Linux uses; QEMU's raspi4b has neither",
    ),
    (
        "registers",
        "byte and half-word reads",
        0x42,
        0,
        "the high half of the capabilities, with SDMA and ADMA2",
    ),
    (
        "*",
        "CMD0 and CMD8",
        0x30,
        2,
        "CMD8 asking for a voltage range that the card lacks (VHS 2) gets no \
         response, as the spec says; QEMU echoes it",
    ),
    (
        "*",
        "CMD0 and CMD8",
        0x10,
        2,
        "no response to CMD8 with VHS 2 (the spec); QEMU echoes it",
    ),
    (
        "*",
        "ACMD41, an inquiry, then with HCS",
        0x10,
        1,
        "the OCR's voltage window is the spec's 2.7 to 3.6 V (bits 15 to \
         23); QEMU sets the reserved bits 8 to 14 too",
    ),
    (
        "*",
        "CMD55 in ready is illegal",
        0x10,
        0,
        "the response register still holds the OCR, whose window differs",
    ),
    (
        "*",
        "CMD2: the CID",
        0x10,
        0,
        "the CID names vmlab's card, QEMU's its own",
    ),
    ("*", "CMD2: the CID", 0x14, 0, "the CID"),
    ("*", "CMD2: the CID", 0x18, 0, "the CID"),
    ("*", "CMD2: the CID", 0x1c, 0, "the CID"),
    ("*", "CMD10: the CID again", 0x10, 0, "the CID"),
    ("*", "CMD10: the CID again", 0x14, 0, "the CID"),
    ("*", "CMD10: the CID again", 0x18, 0, "the CID"),
    ("*", "CMD10: the CID again", 0x1c, 0, "the CID"),
    (
        "*",
        "CMD13 to another card",
        0x10,
        0,
        "the response register still holds the CID",
    ),
    ("*", "CMD13 to another card", 0x14, 0, "the CID"),
    ("*", "CMD13 to another card", 0x18, 0, "the CID"),
    ("*", "CMD13 to another card", 0x1c, 0, "the CID"),
    (
        "*",
        "CMD9: the CSD",
        0x10,
        0,
        "the CSD says what the card does: no partial or misaligned blocks, \
         no write-protect groups, no lock (class 7 and 6 absent from CCC); \
         QEMU's says all of them",
    ),
    ("*", "CMD9: the CSD", 0x14, 0, "the CSD"),
    ("*", "CMD9: the CSD", 0x18, 0, "the CSD"),
    ("*", "CMD9: the CSD", 0x1c, 0, "the CSD"),
    (
        "*",
        "CMD6: query high speed",
        0x20,
        0,
        "the switch status follows the spec: the current function (0) for a \
         group asked for 15, 100 mA, group 2 offering its default only; \
         QEMU answers 15, 1 mA and functions 0, 1 and 6 of group 2",
    ),
    (
        "*",
        "CMD6: switch to high speed",
        0x20,
        0,
        "the switch status",
    ),
    (
        "sdsc",
        "a misaligned address",
        0x30,
        0,
        "the card refuses a read that is not on a block, as a card whose \
         CSD has no READ_BLK_MISALIGN must (ADDRESS_ERROR, no data); QEMU's \
         card reads from any byte",
    ),
    (
        "sdsc",
        "a misaligned address",
        0x10,
        0,
        "ADDRESS_ERROR in the response",
    ),
    ("sdsc", "a misaligned address", 0x24, 0, "no transfer"),
    ("sdsc", "a misaligned address", 0x20, 0, "no data"),
    (
        "*",
        "an open-ended read stopped by CMD12",
        0x24,
        2,
        "the data line reset ends the transfer; on QEMU the present state \
         keeps DAT inhibit and the buffer read enable after it",
    ),
    (
        "*",
        "CMD0 goes back to idle",
        0x24,
        0,
        "QEMU's present state keeps what its data line reset left",
    ),
];

struct Quiet;

impl IrqLine for Quiet {
    fn set_level(&self, _high: bool) {}
}

fn replay(configuration: &str) -> usize {
    let oracle: serde_json::Value = serde_json::from_str(ORACLE).unwrap();
    assert!(
        oracle.get("error").is_none(),
        "the oracle recorded an error"
    );
    let run = oracle["runs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|run| run["configuration"] == configuration)
        .unwrap_or_else(|| panic!("no {configuration} run"));
    let size = run["card_bytes"].as_u64().unwrap();
    let (disk, _file) = image(size, false);
    let memory = GuestMemory::from_ranges(&[(vm_memory::GuestAddress(0), 0x1000)]).unwrap();
    let mut host = Sdhci::new(
        "sdhci",
        memory,
        Arc::new(Quiet),
        None,
        Some(SdCard::new(disk).unwrap()),
    );
    let mut compare = Comparison::new(configuration);
    let mut section = String::new();
    let mut seen = std::collections::HashMap::<u64, usize>::new();
    // The address that QEMU's CMD3 published, from the start: the step
    // follows the response that carries it.
    let qemu_rca = run["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|step| step["op"] == "rca")
        .map(|step| step["value"].as_u64().unwrap() as u32);
    let ours = |value: u64, qemu_rca: Option<u32>| match qemu_rca {
        Some(rca) if (value >> 16) as u32 == rca => u64::from(RCA) << 16 | (value & 0xffff),
        _ => value,
    };
    for step in run["steps"].as_array().unwrap() {
        let number = |key: &str| step[key].as_u64().unwrap();
        match step["op"].as_str().unwrap() {
            "note" => {
                section = step["text"].as_str().unwrap().to_string();
                seen.clear();
                compare.section(&section);
            }
            "rca" => {}
            "read" => {
                let offset = number("address") - BASE;
                let width = number("width") as usize;
                let mut data = [0u8; 8];
                host.read(offset, &mut data[..width]);
                let value = u64::from_le_bytes(data);
                let occurrence = seen.entry(offset).or_default();
                let index = *occurrence;
                *occurrence += 1;
                let allowed = ALLOWED.iter().any(|(run, note, at, from, _)| {
                    (*run == "*" || *run == configuration)
                        && *note == section
                        && *at == offset
                        && index >= *from
                });
                if !allowed {
                    let expected = if offset == 0x10 {
                        ours(number("value"), qemu_rca)
                    } else {
                        number("value")
                    };
                    compare.check(&format!("read {offset:#x} (w{width})"), value, expected);
                }
            }
            "write" => {
                let offset = number("address") - BASE;
                let width = number("width") as usize;
                let value = if offset == 0x08 {
                    ours(number("value"), qemu_rca)
                } else {
                    number("value")
                };
                host.write(offset, &value.to_le_bytes()[..width]);
            }
            other => panic!("unknown oracle op {other}"),
        }
    }
    compare.finish()
}

#[test]
fn the_controller_answers_as_qemu() {
    let compared = replay("registers");
    assert!(compared > 80, "{compared} reads compared");
}

#[test]
fn a_standard_capacity_card_answers_as_qemu() {
    let compared = replay("sdsc");
    assert!(compared > 1400, "{compared} reads compared");
}

#[test]
fn a_high_capacity_card_answers_as_qemu() {
    let compared = replay("sdhc");
    assert!(compared > 1400, "{compared} reads compared");
}

#[test]
fn every_allowed_difference_has_a_reason_and_a_recorded_read() {
    let oracle: serde_json::Value = serde_json::from_str(ORACLE).unwrap();
    for (run, note, offset, from, why) in ALLOWED {
        assert!(!why.is_empty());
        let found = oracle["runs"].as_array().unwrap().iter().any(|candidate| {
            if *run != "*" && candidate["configuration"] != *run {
                return false;
            }
            let mut section = "";
            let mut count = 0;
            candidate["steps"].as_array().unwrap().iter().any(|step| {
                if step["op"] == "note" {
                    section = step["text"].as_str().unwrap();
                    count = 0;
                }
                if section == *note && step["op"] == "read" && step["address"] == BASE + offset {
                    count += 1;
                    return count > *from;
                }
                false
            })
        });
        assert!(found, "{run} / {note} / {offset:#x} / {from}");
    }
}
