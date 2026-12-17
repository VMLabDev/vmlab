//! The body of the fuzz target `e1000` (card #2638, finding N2 of
//! `docs/reviews/fuzz-coverage.md`): the 82540EM driven by a script of
//! register writes over a guest-memory image, with the frames other guests
//! send it (receive) and the timers its link runs. The transmit descriptors,
//! the context descriptors of checksum offload and TCP segmentation, the
//! receive descriptors and the packet buffers are the guest memory the
//! script writes. No socket: the frames the model sends stay on its link,
//! and the script takes them off.
//!
//! The input: one setup byte, then up to
//! [`MAX_OPS`](crate::storage_fuzzing::MAX_OPS) operations of the script.
//! Setup bit 0 skips the preamble (bus mastering on, the carrier up, a
//! transmit ring of 16 descriptors at 0x1000, a receive ring of 16 at
//! 0x2000 with 2 KiB buffers from 0x1_0000, both enabled, promiscuous,
//! receive checksum offload and every interrupt on).
//!
//! The oracle, beyond a panic, a sanitizer report and libFuzzer's limits:
//! a snapshot of the model restores into the model, and the restored model
//! saves the same bytes.
//!
//! `fuzz/fuzz_targets/e1000.rs` calls this body through the crate, which
//! the fuzz crate builds with `--cfg fuzzing`. The tests run it over a
//! seeded mutator.

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::E1000;
use crate::nic::LinkClient;
use crate::storage_fuzzing::{Input, Interrupts, MAX_OPS, fill, memory};
use crate::{GuestMemory, PciDevice, Resettable, Snapshot};

const MAC: [u8; 6] = [0x52, 0x54, 0x00, 0x26, 0x38, 0x01];

/// Run one input.
pub fn one(data: &[u8]) {
    run(data);
}

/// [`one`], with the guest memory it leaves, for the tests.
fn run(data: &[u8]) -> Option<GuestMemory> {
    let mut input = Input::new(data);
    let flags = input.u8()?;
    let memory = memory();
    let mut nic = E1000::new(
        "e1000-fuzz",
        MAC,
        memory.clone(),
        Arc::new(Interrupts::default()),
    )
    .expect("a socket pair for the link");
    let start = Instant::now();
    let write = |nic: &mut E1000, offset: u64, value: u32| {
        nic.bar_write(0, offset, &value.to_le_bytes());
    };

    if flags & 1 == 0 {
        nic.config_write(1, 0, &[7]);
        nic.link_changed(true);
        for i in 0..16u64 {
            let mut desc = [0u8; 16];
            desc[..8].copy_from_slice(&(0x1_0000 + i * 0x800).to_le_bytes());
            fill(&memory, 0x2000 + i as u32 * 16, &desc);
        }
        write(&mut nic, super::TDBAL as u64, 0x1000);
        write(&mut nic, super::TDLEN as u64, 16 * 16);
        write(
            &mut nic,
            super::TCTL as u64,
            super::TCTL_EN | 0x0f << 4 | 0x40 << 12,
        );
        write(&mut nic, super::RDBAL as u64, 0x2000);
        write(&mut nic, super::RDLEN as u64, 16 * 16);
        write(&mut nic, super::RDT as u64, 15);
        write(
            &mut nic,
            super::RXCSUM as u64,
            super::RXCSUM_IPOFL | super::RXCSUM_TUOFL,
        );
        write(&mut nic, super::IMS as u64, u32::MAX);
        write(
            &mut nic,
            super::RCTL as u64,
            super::RCTL_EN
                | super::RCTL_UPE
                | super::RCTL_MPE
                | super::RCTL_BAM
                | super::RCTL_SECRC,
        );
    }

    for _ in 0..MAX_OPS {
        let Some(op) = input.u8() else { break };
        match op % 12 {
            0 | 1 => {
                let (Some(offset), Some(pick), Some(value)) =
                    (input.u32(), input.u8(), input.u64())
                else {
                    break;
                };
                let width = Input::width(pick);
                // The MMIO window is 128 KiB; the I/O window 64 bytes.
                let (bar, offset) = if pick & 4 == 0 {
                    (0, u64::from(offset) % super::MMIO_SIZE)
                } else {
                    (1, u64::from(offset) % super::IO_SIZE)
                };
                if op % 12 == 0 {
                    nic.bar_write(bar, offset, &value.to_le_bytes()[..width]);
                } else {
                    let mut bytes = [0; 8];
                    nic.bar_read(bar, offset, &mut bytes[..width]);
                }
            }
            2 => {
                let (Some(reg), Some(pick), Some(value)) = (input.u8(), input.u8(), input.u32())
                else {
                    break;
                };
                let width = Input::width(pick).min(4);
                nic.config_write(
                    usize::from(reg % 64),
                    u64::from(pick >> 2 & 3),
                    &value.to_le_bytes()[..width],
                );
            }
            3 => {
                let Some(reg) = input.u8() else { break };
                nic.config_read(usize::from(reg));
            }
            4 => {
                let (Some(offset), Some(len)) = (input.u32(), input.u16()) else {
                    break;
                };
                fill(&memory, offset, input.up_to(usize::from(len % 4096)));
            }
            5 => {
                // A frame from the switch, of up to 16 KiB: past a jumbo
                // frame and the largest receive buffer.
                let Some(len) = input.u16() else { break };
                let frame = input.up_to(usize::from(len % 0x4001));
                let _ = nic.receive(frame);
            }
            6 => {
                // The link's worker runs the timers, at a time up to about
                // 65 ms from the start, which may be before an earlier one.
                let Some(us) = input.u16() else { break };
                let _ = nic.poll_timers(start + Duration::from_micros(u64::from(us)));
            }
            7 => {
                drop(nic.link().take_sent());
            }
            8 => {
                let Some(up) = input.u8() else { break };
                nic.link_changed(up & 1 != 0);
            }
            9 => {
                Resettable::reset(&mut nic).expect("reset");
            }
            10 => {
                Snapshot::quiesce(&mut nic);
                let saved = nic.save_state().expect("save the model");
                nic.restore_state(&saved)
                    .expect("restore what the model saved");
                assert_eq!(
                    nic.save_state().expect("save again"),
                    saved,
                    "a restored model saves the same state"
                );
                Snapshot::resume_snapshot(&mut nic);
            }
            _ => {
                // Make descriptors available: the tail of the transmit
                // ring, or of the receive ring.
                let (Some(pick), Some(tail)) = (input.u8(), input.u16()) else {
                    break;
                };
                let register = if pick & 1 == 0 {
                    super::TDT
                } else {
                    super::RDT
                };
                write(&mut nic, register as u64, u32::from(tail));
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

    fn put_fill(data: &mut Vec<u8>, at: u32, bytes: &[u8]) {
        data.push(4);
        data.extend_from_slice(&at.to_le_bytes());
        data.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
        data.extend_from_slice(bytes);
    }

    /// An Ethernet, IPv4 and TCP header and `payload` bytes after it.
    fn tcp_frame(payload: usize) -> Vec<u8> {
        let mut frame = vec![0u8; 54 + payload];
        frame[..6].copy_from_slice(&MAC);
        frame[6..12].copy_from_slice(&[0x52, 0x54, 0, 0, 0, 2]);
        frame[12..14].copy_from_slice(&[0x08, 0x00]);
        frame[14] = 0x45;
        frame[16..18].copy_from_slice(&((40 + payload) as u16).to_be_bytes());
        frame[22] = 64;
        frame[23] = 6;
        frame[26..34].copy_from_slice(&[10, 0, 0, 2, 10, 0, 0, 1]);
        frame[34..38].copy_from_slice(&[0x30, 0x39, 0, 80]);
        frame[46] = 0x50;
        frame[47] = 0x18;
        for (i, byte) in frame[54..].iter_mut().enumerate() {
            *byte = i as u8;
        }
        frame
    }

    /// What a driver and the switch do on the preamble's rings: a legacy
    /// frame, then a TCP segmentation of 3000 bytes in segments of 1000
    /// with both checksums, a received TCP frame and a broadcast, the
    /// timers, and a snapshot.
    fn seed() -> Vec<u8> {
        let mut data = vec![0];
        put_fill(&mut data, 0x8000, &tcp_frame(3000));
        let mut ring = Vec::new();
        // A legacy descriptor: 60 bytes, EOP, IFCS, RS.
        let mut legacy = [0u8; 16];
        legacy[..8].copy_from_slice(&0x8000u64.to_le_bytes());
        legacy[8..10].copy_from_slice(&60u16.to_le_bytes());
        legacy[11] = 0x0b;
        ring.extend_from_slice(&legacy);
        // A context descriptor: IP at 14 (checksum at 24, to 33), TCP at
        // 34 (checksum at 50), header 54 bytes, MSS 1000; TCP, IPv4, TSE.
        let mut context = [0u8; 16];
        context[..8].copy_from_slice(&[14, 24, 33, 0, 34, 50, 0, 0]);
        context[11] = 0x20 | 0x08 | 0x04 | 0x03;
        context[13] = 54;
        context[14..16].copy_from_slice(&1000u16.to_le_bytes());
        ring.extend_from_slice(&context);
        // A data descriptor of the whole frame: DEXT, TSE, EOP, RS, with
        // both checksums inserted.
        let mut segment = [0u8; 16];
        segment[..8].copy_from_slice(&0x8000u64.to_le_bytes());
        segment[8..12].copy_from_slice(&(3054u32 | 1 << 20).to_le_bytes());
        segment[11] = 0x20 | 0x08 | 0x04 | 0x01;
        segment[13] = 3;
        ring.extend_from_slice(&segment);
        put_fill(&mut data, 0x1000, &ring);
        // TDT 3.
        data.extend_from_slice(&[11, 0]);
        data.extend_from_slice(&3u16.to_le_bytes());
        // A TCP frame and a broadcast from the switch.
        let frame = tcp_frame(100);
        data.push(5);
        data.extend_from_slice(&(frame.len() as u16).to_le_bytes());
        data.extend_from_slice(&frame);
        let mut broadcast = vec![0xff; 6];
        broadcast.extend_from_slice(&[0x52, 0x54, 0, 0, 0, 2, 0x08, 0x06]);
        broadcast.resize(60, 0);
        data.push(5);
        data.extend_from_slice(&(broadcast.len() as u16).to_le_bytes());
        data.extend_from_slice(&broadcast);
        // The timers, the sent frames, a snapshot, ICR read.
        data.extend_from_slice(&[6, 0xff, 0xff, 7, 10, 1]);
        data.extend_from_slice(&(super::super::ICR as u32).to_le_bytes());
        data.push(2);
        data.extend_from_slice(&[0; 8]);
        data
    }

    #[test]
    fn the_seed_sends_segments_and_receives() {
        use vm_memory::{Bytes, GuestAddress};
        let mut data = seed();
        let memory = run(&data).unwrap();
        // The three transmit descriptors are done, and so are the first
        // two receive descriptors, the first with the TCP frame's length.
        for at in [0x1000u64, 0x1010, 0x1020, 0x2000, 0x2010] {
            let status: u8 = memory.read_obj(GuestAddress(at + 12)).unwrap();
            assert_eq!(status & 1, 1, "descriptor at {at:#x} is done");
        }
        let length: u16 = memory.read_obj(GuestAddress(0x2008)).unwrap();
        assert_eq!(length, 154);
        // The same script with no preamble.
        data[0] = 1;
        one(&data);
    }

    #[test]
    fn a_segmentation_sends_one_frame_per_mss() {
        // The seed's segmentation, through the model's own `segment`.
        let frame = tcp_frame(3000);
        let ctx = super::super::TxContext {
            ipcss: 14,
            ipcso: 24,
            ipcse: 33,
            tucss: 34,
            tucso: 50,
            tucse: 0,
            tucmd: 3,
            hdrlen: 54,
            mss: 1000,
        };
        let segments = super::super::segment(&frame, &ctx, 3);
        assert_eq!(segments.len(), 3);
        assert!(segments.iter().all(|s| s.len() == 1054));
    }

    /// The merge bar's fuzzing of the model: a fixed count of mutated
    /// scripts, with no wall-clock limit.
    #[test]
    fn the_model_takes_mutated_scripts_without_a_panic() {
        let mut mutator = Mutator::new(0x2640);
        let seed = seed();
        for round in 0..300 {
            let mut data = if round % 2 == 0 {
                seed.clone()
            } else {
                input(&mut mutator, 1)
            };
            let len = 16 + (mutator.step() % 256) as usize;
            let tail = input(&mut mutator, len);
            if round % 3 == 0 {
                data = seed.clone();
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
}
