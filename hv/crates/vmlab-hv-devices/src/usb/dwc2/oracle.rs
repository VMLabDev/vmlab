//! The QEMU qtest oracle for the DWC2 and the MPHI of the Pi 3B (phase
//! raspi RO1, card RC12; `docs/hwref/raspi3b-usb-oracle.json`, recorded by
//! `scripts/raspi3b-usb-oracle.py` from QEMU 11.1.3's `raspi3b`). The test
//! replays each recorded access, each byte put into RAM and each clock step
//! on our models, and compares every read, every byte that a channel wrote
//! into RAM, and the level of the device's interrupt after every read,
//! memory read and clock step. A write's level is not compared: QEMU
//! spreads the packets of a transfer over its frames and ours runs at the
//! enable, and the recording reads a channel only after ten milliseconds.
//! Two mask writes have documented differences from the recording.
//!
//! QEMU puts a `usb-hub` of its own between the DWC2 and the recorded
//! `usb-tablet`, so the device on the root port of the recording is QEMU's
//! full-speed hub. [`QemuHub`] answers the requests of the recording as
//! that hub answered them (its descriptors are the bytes that the
//! recording read back).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use vm_memory::{Bytes, GuestAddress};

use super::{Dwc2, GINTSTS, HAINTMSK, HCHINT};
use crate::bcm2835::mphi::Mphi;
use crate::pl031::Clock;
use crate::qtest_oracle::{Comparison, Line};
use crate::usb::{SetupPacket, UsbDevice, UsbSpeed, UsbTransfer};
use crate::{BusDevice, DeviceError, GuestMemory, Snapshot};

const ORACLE: &str = include_str!("../../../../../docs/hwref/raspi3b-usb-oracle.json");

const DWC2: u64 = 0x3f98_0000;
const MPHI: u64 = 0x3f00_6000;

#[derive(Default)]
struct TestClock(AtomicU64);

impl Clock for TestClock {
    fn now_ns(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

/// QEMU's `usb-hub` as the recording saw it: full speed, eight ports, the
/// tablet's connection on port 1 changed until the host clears it.
#[derive(Default)]
struct QemuHub {
    configuration: u8,
    connect_change: bool,
}

const QEMU_HUB_DEVICE: [u8; 18] = [
    0x12, 0x01, 0x10, 0x01, 0x09, 0x00, 0x00, 0x08, 0x09, 0x04, 0xaa, 0x55, 0x01, 0x01, 0x01, 0x02,
    0x03, 0x01,
];
const QEMU_HUB_CONFIGURATION: [u8; 9] = [0x09, 0x02, 0x19, 0x00, 0x01, 0x01, 0x00, 0xe0, 0x00];

impl UsbDevice for QemuHub {
    fn speed(&self) -> UsbSpeed {
        UsbSpeed::Full
    }
    fn reset(&mut self) {
        self.configuration = 0;
        self.connect_change = true;
    }
    fn control(&mut self, s: SetupPacket, _data: &[u8]) -> UsbTransfer {
        match (s.request_type, s.request, s.value) {
            (0x80, 6, 0x100) => UsbTransfer::Ack(QEMU_HUB_DEVICE.to_vec()),
            (0x80, 6, 0x200) => UsbTransfer::Ack(QEMU_HUB_CONFIGURATION.to_vec()),
            (0x00, 9, value) => {
                self.configuration = value as u8;
                UsbTransfer::Ack(vec![])
            }
            (0x23, 1, 16) if s.index == 1 => {
                self.connect_change = false;
                UsbTransfer::Ack(vec![])
            }
            _ => UsbTransfer::Stall,
        }
    }
    fn transfer(&mut self, endpoint: u8, _data: &[u8], _max: usize) -> UsbTransfer {
        match endpoint {
            0x81 if self.connect_change => UsbTransfer::Ack(vec![0x02, 0x00]),
            0x81 => UsbTransfer::Nak,
            _ => UsbTransfer::Stall,
        }
    }
}

impl Snapshot for QemuHub {
    fn state_id(&self) -> String {
        "qemu-hub".into()
    }
    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        Ok(Vec::new())
    }
    fn restore_state(&mut self, _state: &[u8]) -> Result<(), DeviceError> {
        Ok(())
    }
}

fn bus<'a>(dwc2: &'a mut Option<Dwc2>, mphi: &'a mut Mphi) -> &'a mut dyn BusDevice {
    match dwc2 {
        Some(dwc2) => dwc2,
        None => mphi,
    }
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
    let clock = Arc::new(TestClock::default());
    let line = Arc::new(Line::default());
    let mem = GuestMemory::from_ranges(&[(GuestAddress(0), 1 << 20)]).unwrap();
    let mut dwc2 = Dwc2::new(
        "dwc2",
        mem.clone(),
        0x3fff_ffff,
        line.clone(),
        clock.clone(),
    );
    dwc2.attach(Box::new(QemuHub {
        connect_change: true,
        ..Default::default()
    }))
    .unwrap();
    let mut dwc2 = (configuration == "dwc2").then_some(dwc2);
    let mut mphi = Mphi::new(line.clone());

    let base = if configuration == "dwc2" { DWC2 } else { MPHI };
    let mut compare = Comparison::new(configuration);
    let mut section = String::new();
    let mut allowed = 0;
    let mut unmasked_pending_channel = false;
    for step in run["steps"].as_array().unwrap() {
        // QEMU leaves the aggregate status and line unchanged when HAINTMSK
        // unmasks the already halted channel. The guest sees both update
        // immediately on our model, in either direction.
        let unmask_read = std::mem::take(&mut unmasked_pending_channel);
        let number = |key: &str| step[key].as_u64().unwrap();
        let bytes = |key: &str| -> Vec<u8> {
            let text = step[key].as_str().unwrap();
            (0..text.len() / 2)
                .map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).unwrap())
                .collect()
        };
        match step["op"].as_str().unwrap() {
            "note" => {
                section = step["text"].as_str().unwrap().to_string();
                compare.section(&section);
                continue;
            }
            "read" => {
                let address = number("address");
                let mut expected = number("value");
                if unmask_read {
                    assert_eq!(address, DWC2 + GINTSTS as u64);
                    expected |= u64::from(HCHINT);
                }
                let width = number("width") as usize;
                let mut data = [0u8; 8];
                bus(&mut dwc2, &mut mphi).read(address - base, &mut data[..width]);
                compare.check(
                    &format!("read {address:#x}"),
                    u64::from_le_bytes(data),
                    expected,
                );
            }
            "write" => {
                let address = number("address");
                let width = number("width") as usize;
                let value = number("value").to_le_bytes();
                unmasked_pending_channel =
                    section == "a halt of an idle channel" && address == DWC2 + HAINTMSK as u64;
                bus(&mut dwc2, &mut mphi).write(address - base, &value[..width]);
                continue;
            }
            "poke" => {
                mem.write_slice(&bytes("hex"), GuestAddress(number("address")))
                    .unwrap();
                continue;
            }
            "memory" => {
                let expected = bytes("hex");
                let mut actual = vec![0u8; expected.len()];
                mem.read_slice(&mut actual, GuestAddress(number("address")))
                    .unwrap();
                compare.check(
                    &format!("memory {:#x}", number("address")),
                    actual,
                    expected,
                );
            }
            "step" => {
                clock.0.fetch_add(number("ns"), Ordering::SeqCst);
                // The machine's poll.
                if let Some(dwc2) = &mut dwc2 {
                    dwc2.advance();
                }
                // QEMU raises the line of a transfer that ends in a step
                // after the step's answer: the next read compares it.
                continue;
            }
            other => panic!("unknown oracle op {other}"),
        }
        let high: Vec<u64> = if line.high() { vec![0] } else { vec![] };
        let expected: Vec<u64> = step["irq"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n.as_u64().unwrap())
            .collect();
        if compare_irq_allowed(&section, &high, &expected) {
            allowed += 1;
            continue;
        }
        compare.check("irq", high, if unmask_read { vec![0] } else { expected });
    }
    assert!(allowed <= 1, "{allowed} allowed differences");
    compare.finish()
}

/// QEMU's line stays high when the driver
/// clears the global interrupt mask of GAHBCFG, until the next change of
/// the interrupt status; ours drops at once, as the mask is defined. Ours
/// must be low there.
fn compare_irq_allowed(section: &str, ours: &[u64], qemu: &[u64]) -> bool {
    section == "the global enable off drops the line" && ours.is_empty() && qemu == [0]
}

#[test]
fn the_dwc2_answers_as_qemus_raspi3b() {
    let compared = replay("dwc2");
    assert!(compared > 300, "{compared}");
}

#[test]
fn the_mphi_answers_as_qemus_raspi3b() {
    let compared = replay("mphi");
    assert!(compared > 40, "{compared}");
}
