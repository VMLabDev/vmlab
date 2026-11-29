//! The QEMU qtest oracle for SDHOST, its SD card and the DMA engine of the
//! Pi 3B (phase raspi RO1 for RC11; `docs/hwref/raspi3b-sdhost-oracle.json`,
//! recorded by `scripts/raspi3b-sdhost-oracle.py` from QEMU 11.1.3's
//! `raspi3b`). The replay puts our SDHOST at 0x3f20_2000 with a card on an
//! image of the same size and bytes, our DMA engine with its 15 channels at
//! 0x3f00_7000 with SDHOST's data port on DREQ 13, and RAM below. Every read
//! is compared, RAM and the data port included, and after every step the
//! level of every intercepted interrupt output: SDHOST's line in the card
//! runs, each channel's line in the DMA run.
//!
//! QEMU picks a random relative card address; the step `rca` names it, and
//! the replay puts ours in its place in arguments and responses.
//!
//! What may differ is in `ALLOWED` and `ALLOWED_LINES`, each with its
//! reason.

use std::sync::Arc;

use parking_lot::Mutex;
use vm_memory::{Bytes, GuestAddress};

use super::card::tests::image;
use super::card::{RCA, SdCard};
use super::sdhost::{self, Sdhost};
use crate::bcm2835::dma::{BCM2835_CHANNELS, Dma};
use crate::qtest_oracle::{Comparison, Line};
use crate::{BusDevice, GuestMemory, IrqLine};

const ORACLE: &str = include_str!("../../../../docs/hwref/raspi3b-sdhost-oracle.json");

const SDHOST: u64 = 0x3f20_2000;
const DMA: u64 = 0x3f00_7000;
const RAM: usize = 4 << 20;
const PORT: u32 = 0x7e20_2040;

/// The reads where our answer is not QEMU's: the run (`*` for every run),
/// the note of the section, the address, the first occurrence of a read of
/// that address in the section that may differ, and why.
const ALLOWED: &[(&str, &str, u64, usize, &str)] = &[];

/// The steps after which an interrupt output may differ: the run, the note
/// of the section, and why.
const ALLOWED_LINES: &[(&str, &str, &str)] = &[];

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
    let memory = GuestMemory::from_ranges(&[(GuestAddress(0), RAM)]).unwrap();
    let host_line = Arc::new(Line::default());
    let host = Arc::new(Mutex::new(Sdhost::new(
        "sdhost",
        host_line.clone(),
        Some(SdCard::new(disk).unwrap()),
    )));
    let channel_lines: Vec<Arc<Line>> = (0..BCM2835_CHANNELS)
        .map(|_| Arc::new(Line::default()))
        .collect();
    let mut dma = Dma::new(
        memory.clone(),
        0x3fff_ffff,
        channel_lines
            .iter()
            .map(|line| line.clone() as Arc<dyn IrqLine>)
            .collect(),
    );
    dma.attach(sdhost::DREQ, PORT, host.clone());
    let dma_run = run["intercept"].as_str().unwrap().contains("/dma");
    let levels = || -> Vec<u64> {
        if dma_run {
            (0..BCM2835_CHANNELS as u64)
                .filter(|&channel| channel_lines[channel as usize].high())
                .collect()
        } else if host_line.high() {
            vec![0]
        } else {
            Vec::new()
        }
    };
    let mut compare = Comparison::new(configuration);
    let mut section = String::new();
    let mut seen = std::collections::HashMap::<u64, usize>::new();
    let qemu_rca = run["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|step| step["op"] == "rca")
        .map(|step| step["value"].as_u64().unwrap() as u32);
    let ours = |value: u64| match qemu_rca {
        Some(rca) if (value >> 16) as u32 == rca => u64::from(RCA) << 16 | (value & 0xffff),
        _ => value,
    };
    for step in run["steps"].as_array().unwrap() {
        let number = |key: &str| step[key].as_u64().unwrap();
        let op = step["op"].as_str().unwrap();
        match op {
            "note" => {
                section = step["text"].as_str().unwrap().to_string();
                seen.clear();
                compare.section(&section);
                continue;
            }
            "rca" => continue,
            "read" => {
                let address = number("address");
                let value = if (SDHOST..SDHOST + sdhost::SIZE).contains(&address) {
                    let mut data = [0u8; 4];
                    host.lock().read(address - SDHOST, &mut data);
                    u32::from_le_bytes(data)
                } else if (DMA..DMA + 0x1000).contains(&address) {
                    let mut data = [0u8; 4];
                    dma.read(address - DMA, &mut data);
                    u32::from_le_bytes(data)
                } else {
                    memory.read_obj::<u32>(GuestAddress(address)).unwrap()
                };
                let occurrence = seen.entry(address).or_default();
                let index = *occurrence;
                *occurrence += 1;
                let allowed = ALLOWED.iter().any(|(run, note, at, from, _)| {
                    (*run == "*" || *run == configuration)
                        && *note == section
                        && *at == address
                        && index >= *from
                });
                if !allowed {
                    let expected = if address == SDHOST + 0x10 {
                        ours(number("value"))
                    } else {
                        number("value")
                    };
                    compare.check(
                        &format!("read {address:#x}"),
                        u64::from(value),
                        expected,
                    );
                }
            }
            "write" => {
                let address = number("address");
                let value = number("value") as u32;
                if (SDHOST..SDHOST + sdhost::SIZE).contains(&address) {
                    let value = if address == SDHOST + 0x04 {
                        ours(u64::from(value)) as u32
                    } else {
                        value
                    };
                    host.lock().write(address - SDHOST, &value.to_le_bytes());
                } else if (DMA..DMA + 0x1000).contains(&address) {
                    dma.write(address - DMA, &value.to_le_bytes());
                } else {
                    memory.write_obj(value, GuestAddress(address)).unwrap();
                }
            }
            other => panic!("unknown oracle op {other}"),
        }
        let expected: Vec<u64> = step["irq"]
            .as_array()
            .unwrap()
            .iter()
            .map(|line| line.as_u64().unwrap())
            .collect();
        let allowed = ALLOWED_LINES
            .iter()
            .any(|(run, note, _)| (*run == "*" || *run == configuration) && *note == section);
        if !allowed {
            compare.check(&format!("lines after {op}"), levels(), expected);
        }
    }
    compare.finish()
}

#[test]
fn sdhost_and_a_standard_capacity_card_answer_as_qemu() {
    let compared = replay("sdsc");
    assert!(compared > 2000, "{compared} values compared");
}

#[test]
fn sdhost_and_a_high_capacity_card_answer_as_qemu() {
    let compared = replay("sdhc");
    assert!(compared > 2000, "{compared} values compared");
}

#[test]
fn the_dma_engine_answers_as_qemu() {
    let compared = replay("dma");
    assert!(compared > 400, "{compared} values compared");
}

#[test]
fn every_allowed_difference_has_a_reason_and_a_recorded_step() {
    let oracle: serde_json::Value = serde_json::from_str(ORACLE).unwrap();
    let runs = oracle["runs"].as_array().unwrap();
    let sections = |run: &str| -> Vec<(String, Vec<serde_json::Value>)> {
        let mut out: Vec<(String, Vec<serde_json::Value>)> = Vec::new();
        for candidate in runs {
            if run != "*" && candidate["configuration"] != run {
                continue;
            }
            for step in candidate["steps"].as_array().unwrap() {
                if step["op"] == "note" {
                    out.push((step["text"].as_str().unwrap().into(), Vec::new()));
                } else if let Some(last) = out.last_mut() {
                    last.1.push(step.clone());
                }
            }
        }
        out
    };
    for (run, note, address, from, why) in ALLOWED {
        assert!(!why.is_empty());
        let found = sections(run).iter().any(|(text, steps)| {
            text == note
                && steps
                    .iter()
                    .filter(|step| step["op"] == "read" && step["address"] == *address)
                    .count()
                    > *from
        });
        assert!(found, "{run} / {note} / {address:#x} / {from}");
    }
    for (run, note, why) in ALLOWED_LINES {
        assert!(!why.is_empty());
        assert!(
            sections(run).iter().any(|(text, _)| text == note),
            "{run} / {note}"
        );
    }
}
