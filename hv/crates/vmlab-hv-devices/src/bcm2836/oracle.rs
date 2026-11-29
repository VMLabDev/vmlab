//! The QEMU qtest oracle for the two interrupt controllers of the Pi 3B
//! (phase raspi RO1, card RC10; `docs/hwref/raspi3b-intc-oracle.json`,
//! recorded by `scripts/raspi3b-intc-oracle.py` from QEMU 11.1.3's
//! `raspi3b`). The test replays each recorded access, input level and clock
//! step on our model and compares every read and, after every step, the
//! levels of the outputs that the recording intercepted: the IRQ (0) and
//! FIQ (1) of the legacy controller, and the IRQ or the FIQ of each core of
//! the local controller. Nothing may differ.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use parking_lot::Mutex;

use super::armctrl::ArmController;
use super::local::{CoreLines, LocalController, Timer};
use crate::pl031::Clock;
use crate::qtest_oracle::{Comparison, Line};
use crate::{BusDevice, IrqLine};

const ORACLE: &str = include_str!("../../../../docs/hwref/raspi3b-intc-oracle.json");

const LOCAL: u64 = 0x4000_0000;
const ARMCTRL: u64 = 0x3f00_b200;

#[derive(Default)]
struct TestClock(AtomicU64);

impl Clock for TestClock {
    fn now_ns(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

enum Device {
    Arm(Arc<Mutex<ArmController>>),
    Local(Arc<Mutex<LocalController>>),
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
    let irq: Vec<Arc<Line>> = (0..4).map(|_| Default::default()).collect();
    let fiq: Vec<Arc<Line>> = (0..4).map(|_| Default::default()).collect();
    // The outputs that the recording intercepted, by their number.
    let (device, observed): (Device, Vec<Arc<Line>>) = match configuration {
        "armctrl" => (
            Device::Arm(Arc::new(Mutex::new(ArmController::new(
                irq[0].clone(),
                fiq[0].clone(),
            )))),
            vec![irq[0].clone(), fiq[0].clone()],
        ),
        _ => {
            let lines = (0..4)
                .map(|n| CoreLines {
                    irq: irq[n].clone(),
                    fiq: fiq[n].clone(),
                })
                .collect();
            let local = Arc::new(Mutex::new(LocalController::new(clock.clone(), lines)));
            let observed = if configuration == "local-irq" {
                irq.clone()
            } else {
                fiq.clone()
            };
            (Device::Local(local), observed)
        }
    };
    let input = |name: &str, number: u32| -> Arc<dyn IrqLine> {
        match (&device, name) {
            (Device::Arm(arm), "gpu-irq") => ArmController::gpu_line(arm, number),
            (Device::Arm(arm), "arm-irq") => ArmController::arm_line(arm, number),
            (Device::Local(local), "gpu-irq") => LocalController::gpu_irq_line(local),
            (Device::Local(local), "gpu-fiq") => LocalController::gpu_fiq_line(local),
            (Device::Local(local), timer) => {
                let timer = match timer {
                    "cntpsirq" => Timer::SecurePhysical,
                    "cntpnsirq" => Timer::NonSecurePhysical,
                    "cnthpirq" => Timer::Hypervisor,
                    "cntvirq" => Timer::Virtual,
                    other => panic!("unknown input {other}"),
                };
                LocalController::timer_line(local, number as usize, timer)
            }
            (_, other) => panic!("unknown input {other}"),
        }
    };
    let mut compare = Comparison::new(configuration);
    for step in run["steps"].as_array().unwrap() {
        let number = |key: &str| step[key].as_u64().unwrap();
        let bus = |address: u64, f: &mut dyn FnMut(&mut dyn BusDevice, u64)| match &device {
            Device::Arm(arm) => f(&mut *arm.lock(), address - ARMCTRL),
            Device::Local(local) => f(&mut *local.lock(), address - LOCAL),
        };
        match step["op"].as_str().unwrap() {
            "note" => {
                compare.section(step["text"].as_str().unwrap());
                continue;
            }
            "read" => {
                let address = number("address");
                let width = number("width") as usize;
                let mut data = [0u8; 8];
                bus(address, &mut |device, offset| {
                    device.read(offset, &mut data[..width])
                });
                compare.check(
                    &format!("read {address:#x}"),
                    u64::from_le_bytes(data),
                    number("value"),
                );
            }
            "write" => {
                let address = number("address");
                let width = number("width") as usize;
                let value = number("value").to_le_bytes();
                bus(address, &mut |device, offset| {
                    device.write(offset, &value[..width])
                });
            }
            "input" => {
                input(step["name"].as_str().unwrap(), number("number") as u32)
                    .set_level(step["high"].as_bool().unwrap());
            }
            "step" => {
                clock.0.fetch_add(number("ns"), Ordering::SeqCst);
                if let Device::Local(local) = &device {
                    local.lock().tick();
                }
            }
            other => panic!("unknown oracle op {other}"),
        }
        let high: Vec<u64> = observed
            .iter()
            .enumerate()
            .filter(|(_, line)| line.high())
            .map(|(index, _)| index as u64)
            .collect();
        let expected: Vec<u64> = step["irq"]
            .as_array()
            .unwrap()
            .iter()
            .map(|line| line.as_u64().unwrap())
            .collect();
        compare.check("output levels", high, expected);
    }
    compare.finish()
}

#[test]
fn the_legacy_controller_answers_as_qemu() {
    assert!(replay("armctrl") > 250);
}

#[test]
fn the_local_controller_drives_each_irq_as_qemu() {
    assert!(replay("local-irq") > 600);
}

#[test]
fn the_local_controller_drives_each_fiq_as_qemu() {
    assert!(replay("local-fiq") > 600);
}
