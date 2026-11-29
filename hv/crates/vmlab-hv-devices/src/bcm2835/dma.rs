//! The DMA engine of the BCM2835 family as far as the framebuffer needs it
//! (DESIGN.md RD7): channels 0 to 10, the ones of the layout of the BCM2835,
//! copying memory to memory through chains of control blocks. `bcm2708_fb`
//! scrolls the text console with channel 0 (the legacy API of the Raspberry
//! Pi kernel) and waits until the channel's `ACTIVE` bit clears, so a
//! register file that keeps the bit would hang the console.
//!
//! A channel runs its whole chain when the guest sets `ACTIVE`, before the
//! write returns: it loads each control block (transfer information, source,
//! destination, length, stride, next), copies, sets `INT` where the block
//! asks for an interrupt, and ends with `END` set and `ACTIVE` clear. The
//! interrupt line of a channel is high while its `INT` is set. A transfer
//! that names a peripheral (a bus address in `0x7e00_0000..0x7f00_0000`) or
//! waits on a DREQ is not modelled: it is logged once and skipped, and the
//! chain goes on. The channels from 11 (the 40-bit engine of the BCM2711)
//! keep what is written, with their reset and abort bits clearing at once,
//! as the register file of RC1 did.
//!
//! Sources: RS1, the DMA chapter of "BCM2835 ARM Peripherals" *from
//! memory* (the registers of a channel, the control block, 2D mode);
//! RS3, the tree `bcm2711-rpi-4-b.dtb` (the interrupts of the channels and
//! `brcm,dma-channel-mask`); RS7, Linux's `drivers/video/fbdev/bcm2708_fb.c`,
//! `drivers/dma/bcm2708-dmaengine.c` and `drivers/dma/bcm2835-dma.c` (how
//! the kernel starts a channel and waits on it, and the height minus one of
//! a 2D length), read and not copied.

use std::sync::Arc;

use vm_memory::{Bytes, GuestAddress};

use crate::{BusDevice, DeviceError, GuestMemory, IrqLine, Resettable, Snapshot};

/// The size of the register block of the channels 0 to 14 and the global
/// registers.
pub const SIZE: u64 = 0x1000;
/// The channels of the BCM2835 layout.
pub const CHANNELS: usize = 11;

const CS_ACTIVE: u32 = 1 << 0;
const CS_END: u32 = 1 << 1;
const CS_INT: u32 = 1 << 2;
const CS_ERROR: u32 = 1 << 8;
const CS_ABORT: u32 = 1 << 30;
const CS_RESET: u32 = 1 << 31;
/// The bits of `CS` that the guest sets and reads back: the priorities, the
/// wait for outstanding writes, and the debug pause.
const CS_KEPT: u32 = 0xff << 16 | 1 << 28 | 1 << 29;

const TI_INT_EN: u32 = 1 << 0;
const TI_TDMODE: u32 = 1 << 1;
const TI_D_INC: u32 = 1 << 4;
const TI_D_DREQ: u32 = 1 << 6;
const TI_D_IGNORE: u32 = 1 << 7;
const TI_S_INC: u32 = 1 << 8;
const TI_S_DREQ: u32 = 1 << 10;
const TI_S_IGNORE: u32 = 1 << 11;

const INT_STATUS: u64 = 0xfe0;
const ENABLE: u64 = 0xff0;
/// The largest chain that one start runs: a loop of control blocks ends.
const MAX_BLOCKS: usize = 4096;
/// The largest piece of a transfer that is copied at once.
const PIECE: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Channel {
    cs: u32,
    conblk: u32,
    /// The registers loaded from the last control block: transfer
    /// information, source, destination, length, stride, next.
    block: [u32; 6],
    debug: u32,
}

pub struct Dma {
    memory: GuestMemory,
    /// The bits of a bus address that name RAM.
    bus_mask: u32,
    channels: [Channel; CHANNELS],
    /// Each interrupt line with the channels that drive it.
    lines: Vec<(Arc<dyn IrqLine>, u16)>,
    enable: u32,
    /// The registers of the channels from 11, kept as written.
    upper: Vec<u32>,
    /// Whether a transfer that is not modelled was logged.
    warned: bool,
}

impl Dma {
    /// `lines` is the interrupt line of each of the channels 0 to 10; the
    /// same line may serve two channels, as on the BCM2711 (RS3).
    pub fn new(memory: GuestMemory, bus_mask: u32, lines: Vec<Arc<dyn IrqLine>>) -> Self {
        let mut grouped: Vec<(Arc<dyn IrqLine>, u16)> = Vec::new();
        for (channel, line) in lines.into_iter().enumerate().take(CHANNELS) {
            match grouped
                .iter_mut()
                .find(|(known, _)| Arc::ptr_eq(known, &line))
            {
                Some((_, mask)) => *mask |= 1 << channel,
                None => grouped.push((line, 1 << channel)),
            }
        }
        Self {
            memory,
            bus_mask,
            channels: [Channel::default(); CHANNELS],
            lines: grouped,
            enable: 0,
            upper: vec![0; ((INT_STATUS - CHANNELS as u64 * 0x100) / 4) as usize],
            warned: false,
        }
    }

    fn int_status(&self) -> u16 {
        self.channels
            .iter()
            .enumerate()
            .filter(|(_, channel)| channel.cs & CS_INT != 0)
            .fold(0, |mask, (index, _)| mask | 1 << index)
    }

    fn update(&self) {
        let status = self.int_status();
        for (line, mask) in &self.lines {
            line.set_level(status & mask != 0);
        }
    }

    fn not_modelled(&mut self, what: &str) {
        if !self.warned {
            self.warned = true;
            log::info!("raspi dma: {what} is not modelled; the transfer is skipped");
        }
    }

    /// The RAM address of a bus address, or `None` for a peripheral.
    fn ram(&self, bus: u32) -> Option<u64> {
        ((bus >> 24) != 0x7e).then_some(u64::from(bus & self.bus_mask))
    }

    fn read_ram(&self, address: u64, bytes: &mut [u8]) -> bool {
        self.memory.read_slice(bytes, GuestAddress(address)).is_ok()
    }

    /// Copy one control block's transfer. `false`: an address is outside
    /// RAM.
    fn transfer(
        &mut self,
        ti: u32,
        source: u32,
        destination: u32,
        length: u32,
        stride: u32,
    ) -> bool {
        if ti & (TI_S_DREQ | TI_D_DREQ) != 0 {
            self.not_modelled("a transfer paced by a DREQ");
            return true;
        }
        let (Some(mut from), Some(mut to)) = (self.ram(source), self.ram(destination)) else {
            self.not_modelled("a transfer to or from a peripheral");
            return true;
        };
        let (row, rows) = if ti & TI_TDMODE != 0 {
            (
                (length & 0xffff) as usize,
                ((length >> 16) & 0x3fff) as usize + 1,
            )
        } else {
            ((length & 0x3fff_ffff) as usize, 1)
        };
        let source_stride = i64::from(stride as u16 as i16);
        let destination_stride = i64::from((stride >> 16) as u16 as i16);
        let mut buffer = vec![0u8; row.min(PIECE)];
        for _ in 0..rows {
            let mut done = 0;
            while done < row {
                let count = (row - done).min(PIECE);
                let piece = &mut buffer[..count];
                if ti & TI_S_IGNORE != 0 {
                    piece.fill(0);
                } else if ti & TI_S_INC != 0 {
                    if !self.read_ram(from + done as u64, piece) {
                        return false;
                    }
                } else {
                    // A source that does not move repeats its word.
                    let mut word = [0u8; 4];
                    if !self.read_ram(from, &mut word) {
                        return false;
                    }
                    for (index, byte) in piece.iter_mut().enumerate() {
                        *byte = word[(done + index) % 4];
                    }
                }
                if ti & TI_D_IGNORE == 0 {
                    let (at, bytes) = if ti & TI_D_INC != 0 {
                        (to + done as u64, &piece[..])
                    } else {
                        (to, &piece[count.saturating_sub(4)..])
                    };
                    if self.memory.write_slice(bytes, GuestAddress(at)).is_err() {
                        return false;
                    }
                }
                done += count;
            }
            if ti & TI_S_INC != 0 {
                from = from.wrapping_add(row as u64);
            }
            if ti & TI_D_INC != 0 {
                to = to.wrapping_add(row as u64);
            }
            if rows > 1 {
                from = from.wrapping_add_signed(source_stride);
                to = to.wrapping_add_signed(destination_stride);
            }
        }
        true
    }

    /// Run the chain of control blocks of a channel to its end.
    fn run(&mut self, index: usize) {
        let mut blocks = 0;
        while self.channels[index].conblk != 0 && blocks < MAX_BLOCKS {
            blocks += 1;
            let Some(address) = self.ram(self.channels[index].conblk) else {
                self.channels[index].cs |= CS_ERROR;
                break;
            };
            let mut raw = [0u8; 32];
            if !self.read_ram(address, &mut raw) {
                self.channels[index].cs |= CS_ERROR;
                break;
            }
            let word = |at: usize| u32::from_le_bytes(raw[at * 4..at * 4 + 4].try_into().unwrap());
            let block = [word(0), word(1), word(2), word(3), word(4), word(5)];
            self.channels[index].block = block;
            let [ti, source, destination, length, stride, next] = block;
            if !self.transfer(ti, source, destination, length, stride) {
                log::warn!(
                    "raspi dma: channel {index}: a transfer from {source:#x} to {destination:#x} \
                     leaves RAM"
                );
                self.channels[index].cs |= CS_ERROR;
            }
            if ti & TI_INT_EN != 0 {
                self.channels[index].cs |= CS_INT;
            }
            self.channels[index].conblk = next;
        }
        if blocks == MAX_BLOCKS {
            log::warn!("raspi dma: channel {index}: a chain of {MAX_BLOCKS} blocks was cut");
        }
        let channel = &mut self.channels[index];
        channel.cs = (channel.cs & !CS_ACTIVE) | CS_END;
    }

    fn read_register(&self, offset: u64) -> u32 {
        match offset {
            INT_STATUS => u32::from(self.int_status()),
            ENABLE => self.enable,
            _ if offset < CHANNELS as u64 * 0x100 => {
                let channel = &self.channels[(offset / 0x100) as usize];
                match offset % 0x100 {
                    0x00 => channel.cs,
                    0x04 => channel.conblk,
                    register @ 0x08..=0x1c => channel.block[(register as usize - 8) / 4],
                    0x20 => channel.debug,
                    _ => 0,
                }
            }
            _ => self
                .upper
                .get(self.upper_index(offset))
                .copied()
                .unwrap_or(0),
        }
    }

    fn upper_index(&self, offset: u64) -> usize {
        (offset.saturating_sub(CHANNELS as u64 * 0x100) / 4) as usize
    }

    fn write_register(&mut self, offset: u64, value: u32) {
        match offset {
            INT_STATUS => {}
            ENABLE => self.enable = value,
            _ if offset < CHANNELS as u64 * 0x100 => {
                let index = (offset / 0x100) as usize;
                let channel = &mut self.channels[index];
                match offset % 0x100 {
                    0x00 => {
                        if value & CS_RESET != 0 {
                            *channel = Channel::default();
                        } else {
                            // END and INT clear when 1 is written; ABORT
                            // has nothing to stop.
                            let cleared = channel.cs & !(value & (CS_END | CS_INT));
                            channel.cs = (cleared & !CS_KEPT & !CS_ABORT) | (value & CS_KEPT);
                            if value & CS_ACTIVE != 0 {
                                channel.cs |= CS_ACTIVE;
                                self.run(index);
                            }
                        }
                    }
                    0x04 => channel.conblk = value,
                    // The error bits of DEBUG clear when 1 is written.
                    0x20 => channel.debug &= !(value & 7),
                    _ => {}
                }
            }
            _ => {
                let index = self.upper_index(offset);
                // The reset and abort bits of a channel clear at once.
                let value = if offset.is_multiple_of(0x100) {
                    value & !(CS_RESET | CS_ABORT)
                } else {
                    value
                };
                if let Some(slot) = self.upper.get_mut(index) {
                    *slot = value;
                }
            }
        }
        self.update();
    }
}

impl BusDevice for Dma {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let value = self.read_register(offset & !3);
        super::put(offset, value, data);
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        self.write_register(offset & !3, super::take(offset, data));
    }
}

impl Resettable for Dma {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.channels = [Channel::default(); CHANNELS];
        self.enable = 0;
        self.upper.fill(0);
        self.warned = false;
        self.update();
        Ok(())
    }
}

const MAGIC: &[u8; 8] = b"RPIDMA01";

/// The engine in a snapshot. A chain runs to its end inside the write that
/// starts it, so no transfer is half done.
#[derive(serde::Serialize, serde::Deserialize)]
struct Saved {
    channels: Vec<Channel>,
    enable: u32,
    upper: Vec<u32>,
}

impl Snapshot for Dma {
    fn state_id(&self) -> String {
        "raspi/dma".into()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        super::save_state(
            MAGIC,
            &Saved {
                channels: self.channels.to_vec(),
                enable: self.enable,
                upper: self.upper.clone(),
            },
        )
    }

    fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceError> {
        let saved: Saved = super::load_state(MAGIC, bytes, "raspi/dma")?;
        let channels: [Channel; CHANNELS] = saved.channels.try_into().map_err(|_| {
            DeviceError::State("raspi/dma: the state has another count of channels".into())
        })?;
        if saved.upper.len() != self.upper.len() {
            return Err(DeviceError::State(
                "raspi/dma: the state has another register block".into(),
            ));
        }
        self.channels = channels;
        self.enable = saved.enable;
        self.upper = saved.upper;
        self.update();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    const RAM: u64 = 0x10_0000;
    const BUS: u32 = 0xc000_0000;

    #[derive(Default)]
    struct Line(AtomicBool);

    impl IrqLine for Line {
        fn set_level(&self, high: bool) {
            self.0.store(high, Ordering::SeqCst);
        }
    }

    fn dma() -> (Dma, Vec<Arc<Line>>) {
        let memory = GuestMemory::from_ranges(&[(GuestAddress(RAM), 0x10_0000)]).unwrap();
        let lines: Vec<Arc<Line>> = (0..10).map(|_| Arc::new(Line::default())).collect();
        // Channels 9 and 10 share a line, as on the BCM2711.
        let mut wired: Vec<Arc<dyn IrqLine>> = lines
            .iter()
            .map(|line| line.clone() as Arc<dyn IrqLine>)
            .collect();
        wired.push(wired[9].clone());
        (Dma::new(memory, 0x3fff_ffff, wired), lines)
    }

    fn write(dma: &mut Dma, offset: u64, value: u32) {
        dma.write(offset, &value.to_le_bytes());
    }

    fn read(dma: &mut Dma, offset: u64) -> u32 {
        let mut data = [0; 4];
        dma.read(offset, &mut data);
        u32::from_le_bytes(data)
    }

    fn block(dma: &Dma, at: u64, words: [u32; 8]) {
        let bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        dma.memory.write_slice(&bytes, GuestAddress(at)).unwrap();
    }

    #[test]
    fn a_chain_of_two_blocks_copies_and_interrupts_once_at_its_end() {
        let (mut dma, lines) = dma();
        let source = RAM + 0x1000;
        dma.memory
            .write_slice(b"hello, raspi!!!!", GuestAddress(source))
            .unwrap();
        let inc = TI_S_INC | TI_D_INC;
        block(
            &dma,
            RAM,
            [
                inc,
                BUS | source as u32,
                BUS | (RAM + 0x2000) as u32,
                8,
                0,
                BUS | (RAM + 0x20) as u32,
                0,
                0,
            ],
        );
        block(
            &dma,
            RAM + 0x20,
            [
                inc | TI_INT_EN,
                BUS | (source + 8) as u32,
                BUS | (RAM + 0x2008) as u32,
                8,
                0,
                0,
                0,
                0,
            ],
        );
        write(&mut dma, 0x04, BUS | RAM as u32);
        write(&mut dma, 0x00, CS_ACTIVE);
        let cs = read(&mut dma, 0x00);
        assert_eq!(cs & (CS_ACTIVE | CS_END | CS_INT), CS_END | CS_INT);
        let mut copied = [0u8; 16];
        dma.memory
            .read_slice(&mut copied, GuestAddress(RAM + 0x2000))
            .unwrap();
        assert_eq!(&copied, b"hello, raspi!!!!");
        assert!(lines[0].0.load(Ordering::SeqCst));
        assert_eq!(read(&mut dma, INT_STATUS), 1);
        write(&mut dma, 0x00, CS_INT | CS_END);
        assert_eq!(read(&mut dma, 0x00) & (CS_END | CS_INT), 0);
        assert!(!lines[0].0.load(Ordering::SeqCst));
    }

    #[test]
    fn a_2d_block_copies_rows_from_the_bottom_with_a_negative_stride() {
        let (mut dma, _) = dma();
        // Four rows of 8 bytes, 16 bytes apart: move rows 0 to 2 down by
        // one, from the bottom row upwards, as `bcm2708_fb` copies an area
        // to a lower place.
        let screen = RAM + 0x4000;
        for row in 0..4u8 {
            dma.memory
                .write_slice(&[row + 1; 8], GuestAddress(screen + 16 * u64::from(row)))
                .unwrap();
        }
        let pitch = 16i32;
        let width = 8i32;
        let stride = (((-pitch - width) as u32) << 16) | ((-pitch - width) as u16 as u32);
        let source = BUS | (screen + 16 * 2) as u32;
        let destination = BUS | (screen + 16 * 3) as u32;
        let length = (2 << 16) | 8;
        block(
            &dma,
            RAM,
            [
                TI_S_INC | TI_D_INC | TI_TDMODE,
                source,
                destination,
                length,
                stride,
                0,
                0,
                0,
            ],
        );
        write(&mut dma, 0x04, BUS | RAM as u32);
        write(&mut dma, 0x00, CS_ACTIVE);
        let mut screen_bytes = [0u8; 64];
        dma.memory
            .read_slice(&mut screen_bytes, GuestAddress(screen))
            .unwrap();
        for (row, value) in [1u8, 1, 2, 3].iter().enumerate() {
            assert_eq!(
                &screen_bytes[row * 16..row * 16 + 8],
                &[*value; 8],
                "row {row}"
            );
        }
    }

    #[test]
    fn a_shared_line_stays_high_while_either_channel_interrupts() {
        let (mut dma, lines) = dma();
        for channel in [9u64, 10] {
            block(
                &dma,
                RAM + 0x40 * channel,
                [
                    TI_INT_EN | TI_S_IGNORE | TI_D_INC,
                    0,
                    BUS | 0x18_0000,
                    4,
                    0,
                    0,
                    0,
                    0,
                ],
            );
            write(
                &mut dma,
                channel * 0x100 + 4,
                BUS | (RAM + 0x40 * channel) as u32,
            );
            write(&mut dma, channel * 0x100, CS_ACTIVE);
        }
        assert_eq!(read(&mut dma, INT_STATUS), 0x600);
        write(&mut dma, 0x900, CS_INT);
        assert!(lines[9].0.load(Ordering::SeqCst));
        write(&mut dma, 0xa00, CS_INT);
        assert!(!lines[9].0.load(Ordering::SeqCst));
    }

    #[test]
    fn peripherals_and_dreqs_are_skipped_and_a_reset_clears_the_channel() {
        let (mut dma, _) = dma();
        block(
            &dma,
            RAM,
            [
                TI_S_INC | TI_D_DREQ,
                BUS | RAM as u32,
                0x7e20_1000,
                4,
                0,
                0,
                0,
                0,
            ],
        );
        write(&mut dma, 0x104, BUS | RAM as u32);
        write(&mut dma, 0x100, CS_ACTIVE | 1 << 16);
        assert_eq!(read(&mut dma, 0x100), CS_END | 1 << 16);
        assert_eq!(read(&mut dma, 0x108), TI_S_INC | TI_D_DREQ);
        write(&mut dma, 0x100, CS_RESET);
        assert_eq!(read(&mut dma, 0x100), 0);
        // The 40-bit channels keep what is written, without reset and abort.
        write(&mut dma, 0xb00, CS_RESET | 5);
        assert_eq!(read(&mut dma, 0xb00), 5);
    }
}
