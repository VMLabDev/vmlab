//! The bodies of the fuzz targets `xhci` and `uhci` (card #2638, finding N2
//! of `docs/reviews/fuzz-coverage.md`): each controller driven by a script of
//! register writes over a guest-memory image, with emulated devices behind
//! it and no host device: the tablet, the keyboard, and a hub with a
//! keyboard and a tablet on its ports.
//!
//! The input: one setup byte, then up to
//! [`MAX_OPS`](crate::storage_fuzzing::MAX_OPS) operations of the script.
//! Setup bit 0 skips the preamble (bus mastering on and the controller's
//! lists placed and started, as a driver does), bit 1 puts the hub in place
//! of the keyboard. The guest memory is that of
//! [`storage_fuzzing`](crate::storage_fuzzing): a TRB ring, a context, a
//! frame list, a queue head or a transfer descriptor is what the script
//! writes there.
//!
//! The oracle, beyond a panic, a sanitizer report and libFuzzer's limits:
//! a snapshot of the controller restores into the controller, and the
//! restored controller saves again. The bytes are not compared: the HID
//! devices and the xHCI's interval counters save time that has passed.
//!
//! `fuzz/fuzz_targets/xhci.rs` and `uhci.rs` call these bodies through the
//! crate, which the fuzz crate builds with `--cfg fuzzing`. The tests run
//! them over a seeded mutator.

use std::sync::Arc;

use super::{
    Hub, Keyboard, LAN9514_HUB, PointerEvent, Tablet, UhciController, UsbAudio, XhciController,
};
use crate::audio::null::NullHost;
use crate::storage_fuzzing::{Input, Interrupts, MAX_OPS, fill, memory};
use crate::{PciDevice, Resettable, Snapshot};

/// The qcodes a script presses: letters, a modifier, a key the keyboard
/// maps elsewhere, and one it refuses.
const KEYS: [&str; 6] = ["a", "z", "shift", "ret", "kp_enter", "no-such-key"];

/// A hub with a keyboard and a tablet behind it.
fn hub() -> Box<Hub> {
    let mut hub = Hub::new(LAN9514_HUB);
    hub.attach(1, Box::new(Keyboard::new("fuzz-hub-keyboard")))
        .expect("attach the keyboard to the hub");
    hub.attach(2, Box::new(Tablet::new("fuzz-hub-tablet")))
        .expect("attach the tablet to the hub");
    Box::new(hub)
}

fn pointer(input: &mut Input<'_>) -> Option<PointerEvent> {
    Some(PointerEvent {
        x: input.u16()?,
        y: input.u16()?,
        buttons: input.u8()?,
        wheel: input.u8()? as i8,
    })
}

/// A snapshot round trip: the saved state restores, and the restored
/// controller saves.
fn round_trip(device: &mut dyn Snapshot) {
    let saved = device.save_state().expect("save the controller");
    device
        .restore_state(&saved)
        .expect("restore what the controller saved");
    device.save_state().expect("save the restored controller");
}

/// Run one input against the xHCI.
pub fn xhci(data: &[u8]) {
    run_xhci(data);
}

/// [`xhci`], with the guest memory it leaves, for the tests.
fn run_xhci(data: &[u8]) -> Option<crate::GuestMemory> {
    let mut input = Input::new(data);
    let flags = input.u8()?;
    let memory = memory();
    let interrupts = Arc::new(Interrupts::default());
    let mut hc = XhciController::new("xhci-fuzz", memory.clone(), interrupts.clone(), None);
    // The tablet is on port 5 already.
    if flags & 2 == 0 {
        hc.attach(6, Box::new(Keyboard::new("fuzz-keyboard")))
            .expect("attach the keyboard");
    } else {
        hc.attach(6, hub()).expect("attach the hub");
    }
    let write = |hc: &mut XhciController, offset: u64, value: u32| {
        hc.bar_write(0, offset, &value.to_le_bytes());
    };

    if flags & 1 == 0 {
        // Memory space and bus mastering, a controller reset, MSI-X on
        // with vector 0 unmasked, one event ring segment of 256 TRBs at
        // 0x3000 (its table at 0x2000), the command ring at 0x1000, the
        // device context array at 0x4000, 64 slots, then run.
        hc.config_write(1, 0, &6u16.to_le_bytes());
        write(&mut hc, 0x40, 2);
        hc.config_write(0x90 / 4, 3, &[0x80]);
        write(&mut hc, 0x3000, 0xfee0_0000);
        write(&mut hc, 0x3008, 0x40);
        write(&mut hc, 0x300c, 0);
        fill(&memory, 0x2000, &0x3000u64.to_le_bytes());
        fill(&memory, 0x2008, &256u32.to_le_bytes());
        write(&mut hc, 0x1028, 1);
        write(&mut hc, 0x1030, 0x2000);
        write(&mut hc, 0x1038, 0x3000);
        write(&mut hc, 0x1020, 2);
        write(&mut hc, 0x58, 0x1001);
        write(&mut hc, 0x70, 0x4000);
        write(&mut hc, 0x78, 64);
        write(&mut hc, 0x40, 5);
    }

    for _ in 0..MAX_OPS {
        let Some(op) = input.u8() else { break };
        match op % 12 {
            0 | 1 => {
                let (Some(offset), Some(pick), Some(value)) =
                    (input.u16(), input.u8(), input.u64())
                else {
                    break;
                };
                let width = Input::width(pick);
                let offset = u64::from(offset & 0x3fff);
                if op % 12 == 0 {
                    hc.bar_write(0, offset, &value.to_le_bytes()[..width]);
                } else {
                    let mut bytes = [0; 8];
                    hc.bar_read(0, offset, &mut bytes[..width]);
                }
            }
            2 => {
                let (Some(reg), Some(pick), Some(value)) = (input.u8(), input.u8(), input.u32())
                else {
                    break;
                };
                let width = Input::width(pick).min(4);
                hc.config_write(
                    usize::from(reg % 64),
                    u64::from(pick >> 2 & 3),
                    &value.to_le_bytes()[..width],
                );
            }
            3 => {
                let Some(reg) = input.u8() else { break };
                hc.config_read(usize::from(reg));
            }
            4 => {
                let (Some(offset), Some(len)) = (input.u32(), input.u16()) else {
                    break;
                };
                fill(&memory, offset, input.up_to(usize::from(len % 4096)));
            }
            5 => {
                // A doorbell: the command ring's (0) or a slot's.
                let (Some(slot), Some(target)) = (input.u8(), input.u8()) else {
                    break;
                };
                write(
                    &mut hc,
                    0x2000 + u64::from(slot % 65) * 4,
                    u32::from(target),
                );
            }
            6 => hc.poll(),
            7 => {
                let Some(event) = pointer(&mut input) else {
                    break;
                };
                let _ = hc.inject_pointer(event);
            }
            8 => {
                let Some(pick) = input.u8() else { break };
                let key = KEYS[usize::from(pick >> 1) % KEYS.len()];
                let _ = hc.inject_key(key, pick & 1 != 0);
            }
            9 => {
                Resettable::reset(&mut hc).expect("reset");
            }
            10 => round_trip(&mut hc),
            _ => {
                // Unplug a root port's device, or plug one into a free port.
                let Some(pick) = input.u8() else { break };
                let port = 1 + pick % 8;
                if !hc.port_free(port) {
                    drop(hc.detach(port));
                } else {
                    let device: Box<dyn super::UsbDevice> = match pick >> 3 & 3 {
                        0 => Box::new(Keyboard::new("fuzz-late-keyboard")),
                        1 => Box::new(Tablet::new("fuzz-late-tablet")),
                        2 => Box::new(UsbAudio::new("fuzz-audio", Arc::new(NullHost))),
                        _ => hub(),
                    };
                    // A USB 2 device on a USB 3 port is refused.
                    let _ = hc.attach(port, device);
                }
            }
        }
    }
    Some(memory)
}

/// Run one input against the UHCI.
pub fn uhci(data: &[u8]) {
    run_uhci(data);
}

/// [`uhci`], with the guest memory it leaves, for the tests.
fn run_uhci(data: &[u8]) -> Option<crate::GuestMemory> {
    let mut input = Input::new(data);
    let flags = input.u8()?;
    let memory = memory();
    let interrupts = Arc::new(Interrupts::default());
    let mut hc = UhciController::new("uhci-fuzz", memory.clone(), interrupts);
    hc.attach(1, Box::new(Tablet::full_speed("fuzz-tablet")))
        .expect("attach the tablet");
    if flags & 2 == 0 {
        hc.attach(2, Box::new(Keyboard::new("fuzz-keyboard")))
            .expect("attach the keyboard");
    } else {
        hc.attach(2, hub()).expect("attach the hub");
    }

    if flags & 1 == 0 {
        // I/O space and bus mastering, the frame list at 0x1000, every
        // interrupt enabled, both ports reset and enabled, then run.
        hc.config_write(1, 0, &[5]);
        hc.write(8, &0x1000u32.to_le_bytes());
        hc.write(4, &0xfu16.to_le_bytes());
        for port in [0x10, 0x12] {
            hc.write(port, &0x200u16.to_le_bytes());
            hc.write(port, &0u16.to_le_bytes());
            hc.write(port, &4u16.to_le_bytes());
        }
        hc.write(0, &1u16.to_le_bytes());
    }

    for _ in 0..MAX_OPS {
        let Some(op) = input.u8() else { break };
        match op % 10 {
            0 | 1 => {
                let (Some(offset), Some(pick), Some(value)) = (input.u8(), input.u8(), input.u32())
                else {
                    break;
                };
                // Widths 1, 2, 4 and 8: QEMU's decoder ignores the last.
                let width = Input::width(pick);
                let offset = u64::from(offset % 32);
                let mut bytes = [0; 8];
                bytes[..4].copy_from_slice(&value.to_le_bytes());
                if op % 10 == 0 {
                    hc.bar_write(4, offset, &bytes[..width]);
                } else {
                    hc.bar_read(4, offset, &mut bytes[..width]);
                }
            }
            2 => {
                let (Some(reg), Some(pick), Some(value)) = (input.u8(), input.u8(), input.u32())
                else {
                    break;
                };
                let width = Input::width(pick).min(4);
                hc.config_write(
                    usize::from(reg % 64),
                    u64::from(pick >> 2 & 3),
                    &value.to_le_bytes()[..width],
                );
            }
            3 => {
                let Some(reg) = input.u8() else { break };
                hc.config_read(usize::from(reg));
            }
            4 => {
                let (Some(offset), Some(len)) = (input.u32(), input.u16()) else {
                    break;
                };
                fill(&memory, offset, input.up_to(usize::from(len % 4096)));
            }
            5 => {
                // Running time: up to about 4.3 s, which runs the most
                // frames one call runs.
                let Some(ns) = input.u32() else { break };
                hc.advance(u64::from(ns));
            }
            6 => {
                let Some(event) = pointer(&mut input) else {
                    break;
                };
                let _ = hc.inject_pointer(event);
            }
            7 => {
                Resettable::reset(&mut hc).expect("reset");
            }
            8 => round_trip(&mut hc),
            _ => {
                // A late attach: both ports are taken, so it is refused.
                let Some(pick) = input.u8() else { break };
                let _ = hc.attach(pick % 4, Box::new(Keyboard::new("fuzz-late-keyboard")));
            }
        }
    }
    Some(memory)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apple::agx::fuzzing::Mutator;
    use crate::storage_fuzzing::tests::input;

    fn put_fill(data: &mut Vec<u8>, op: u8, at: u32, bytes: &[u8]) {
        data.push(op);
        data.extend_from_slice(&at.to_le_bytes());
        data.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
        data.extend_from_slice(bytes);
    }

    fn trb(parameter: u64, status: u32, control: u32) -> [u8; 16] {
        let mut t = [0; 16];
        t[..8].copy_from_slice(&parameter.to_le_bytes());
        t[8..12].copy_from_slice(&status.to_le_bytes());
        t[12..].copy_from_slice(&(control | 1).to_le_bytes());
        t
    }

    /// What a driver does on the xHCI of the preamble: reset root port 5
    /// (the tablet), Enable Slot, Address Device, then GET_DESCRIPTOR of
    /// the device on its control endpoint, and a snapshot.
    fn xhci_seed() -> Vec<u8> {
        let mut data = vec![0];
        let mmio = |data: &mut Vec<u8>, offset: u16, value: u32| {
            data.push(0);
            data.extend_from_slice(&offset.to_le_bytes());
            data.push(2);
            data.extend_from_slice(&u64::from(value).to_le_bytes());
        };
        // PORTSC of port 5: power and reset.
        mmio(&mut data, 0x480, 0x210);
        // The command ring: Enable Slot, Address Device of slot 1.
        let mut commands = Vec::new();
        commands.extend_from_slice(&trb(0, 0, 9 << 10));
        commands.extend_from_slice(&trb(0x6000, 0, 11 << 10 | 1 << 24));
        put_fill(&mut data, 4, 0x1000, &commands);
        // Slot 1's output context at 0x5000.
        put_fill(&mut data, 4, 0x4008, &0x5000u64.to_le_bytes());
        // The input context: add the slot and EP0, root port 5, high
        // speed, EP0 a control endpoint of 64 bytes with its ring at 0x7000.
        let mut context = vec![0u8; 0x60];
        context[4..8].copy_from_slice(&3u32.to_le_bytes());
        context[0x20..0x24].copy_from_slice(&(3u32 << 20 | 1 << 27).to_le_bytes());
        context[0x24..0x28].copy_from_slice(&(5u32 << 16).to_le_bytes());
        context[0x44..0x48].copy_from_slice(&(4u32 << 3 | 64 << 16).to_le_bytes());
        context[0x48..0x50].copy_from_slice(&0x7001u64.to_le_bytes());
        put_fill(&mut data, 4, 0x6000, &context);
        // The control transfer: setup, data into 0x9000, status.
        let mut transfer = Vec::new();
        let setup = u64::from_le_bytes([0x80, 6, 0, 1, 0, 0, 18, 0]);
        transfer.extend_from_slice(&trb(setup, 8, 2 << 10 | 64 | 3 << 16));
        transfer.extend_from_slice(&trb(0x9000, 18, 3 << 10 | 4 | 1 << 16));
        transfer.extend_from_slice(&trb(0, 0, 4 << 10 | 32));
        put_fill(&mut data, 4, 0x7000, &transfer);
        // Ring the command doorbell, then slot 1's on EP0, then poll.
        data.extend_from_slice(&[5, 0, 0, 5, 1, 1, 6]);
        // A pointer event and a key, a snapshot, a reset.
        data.extend_from_slice(&[7, 0x10, 0, 0x20, 0, 1, 0]);
        data.extend_from_slice(&[8, 1, 10, 9]);
        data
    }

    /// What a driver does on the UHCI of the preamble: a frame list whose
    /// first entry is a queue head holding SETUP, IN and OUT TDs for
    /// GET_DESCRIPTOR at address 0 (the tablet answers after its port's
    /// reset), then two frames, a snapshot and a reset.
    fn uhci_seed() -> Vec<u8> {
        let mut data = vec![0];
        // The first 16 frames: a write holds less than 4 KiB.
        let mut frame_list = Vec::new();
        for _ in 0..16 {
            frame_list.extend_from_slice(&(0x2000u32 | 2).to_le_bytes());
        }
        put_fill(&mut data, 4, 0x1000, &frame_list);
        let td = |link: u32, pid: u8, length: u32, buffer: u32| {
            let mut t = [0u8; 16];
            t[..4].copy_from_slice(&link.to_le_bytes());
            t[4..8].copy_from_slice(&(1u32 << 23 | 3 << 27).to_le_bytes());
            let token = u32::from(pid) | (length.wrapping_sub(1) & 0x7ff) << 21;
            t[8..12].copy_from_slice(&token.to_le_bytes());
            t[12..16].copy_from_slice(&buffer.to_le_bytes());
            t
        };
        let mut queue = Vec::new();
        // The queue head: no horizontal link, its element the first TD.
        queue.extend_from_slice(&1u32.to_le_bytes());
        queue.extend_from_slice(&0x2020u32.to_le_bytes());
        queue.extend_from_slice(&[0; 24]);
        queue.extend_from_slice(&td(0x2030 | 4, 0x2d, 8, 0x3000));
        queue.extend_from_slice(&td(0x2040 | 4, 0x69, 18, 0x3100));
        queue.extend_from_slice(&td(1, 0xe1, 0, 0));
        put_fill(&mut data, 4, 0x2000, &queue);
        put_fill(&mut data, 4, 0x3000, &[0x80, 6, 0, 1, 0, 0, 18, 0]);
        data.push(5);
        data.extend_from_slice(&3_000_000u32.to_le_bytes());
        data.extend_from_slice(&[6, 0x10, 0, 0x20, 0, 1, 0, 8, 7]);
        data
    }

    /// Mutate `seed` as the bodies' tests of #2562 do, `rounds` times.
    fn mutated(seed: &[u8], key: u64, rounds: usize, mut one: impl FnMut(&[u8])) {
        let mut mutator = Mutator::new(key);
        for round in 0..rounds {
            let mut data = if round % 2 == 0 {
                seed.to_vec()
            } else {
                input(&mut mutator, 1)
            };
            let len = 16 + (mutator.step() % 256) as usize;
            let tail = input(&mut mutator, len);
            if round % 3 == 0 {
                data = seed.to_vec();
                let at = 1 + (mutator.step() as usize % (data.len() - 1));
                for (i, byte) in tail.iter().take(8).enumerate() {
                    if let Some(slot) = data.get_mut(at + i) {
                        *slot = *byte;
                    }
                }
            } else {
                data.extend_from_slice(&tail);
            }
            one(&data);
        }
    }

    /// The first bytes of the tablet's device descriptor at `at`.
    fn descriptor(memory: &crate::GuestMemory, at: u64) -> [u8; 2] {
        use vm_memory::{Bytes, GuestAddress};
        let mut bytes = [0; 2];
        memory.read_slice(&mut bytes, GuestAddress(at)).unwrap();
        bytes
    }

    #[test]
    fn the_xhci_seed_enumerates_the_tablet() {
        let memory = run_xhci(&xhci_seed()).unwrap();
        assert_eq!(descriptor(&memory, 0x9000), [18, 1]);
        let mut hub = xhci_seed();
        hub[0] = 2;
        let memory = run_xhci(&hub).unwrap();
        assert_eq!(descriptor(&memory, 0x9000), [18, 1]);
    }

    #[test]
    fn the_uhci_seed_reads_a_descriptor() {
        let memory = run_uhci(&uhci_seed()).unwrap();
        assert_eq!(descriptor(&memory, 0x3100), [18, 1]);
        let mut hub = uhci_seed();
        hub[0] = 2;
        let memory = run_uhci(&hub).unwrap();
        assert_eq!(descriptor(&memory, 0x3100), [18, 1]);
    }

    /// The merge bar's fuzzing of the xHCI: a fixed count of mutated
    /// scripts, with no wall-clock limit.
    #[test]
    fn the_xhci_takes_mutated_scripts_without_a_panic() {
        mutated(&xhci_seed(), 0x2638, 300, xhci);
    }

    /// The same for the UHCI.
    #[test]
    fn the_uhci_takes_mutated_scripts_without_a_panic() {
        mutated(&uhci_seed(), 0x2639, 300, uhci);
    }
}
