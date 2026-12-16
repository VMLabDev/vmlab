//! The body of the fuzz target `device_state` (card #2594, finding N4 of
//! `docs/reviews/fuzz-coverage.md`): what a vmstate stream hands each
//! device model's `restore_state` on a load. A template or a disk image
//! carries the stream, so every section is hostile. [`one`] builds one model,
//! restores a section into it and then drives the restored model with a
//! script of register accesses, over the guest-memory image of
//! [`storage_fuzzing`](crate::storage_fuzzing) where the model reaches guest
//! memory. `fuzz/fuzz_targets/device_state.rs` compiles this module with the
//! models by their paths; the tests run it over a seeded mutator, so the
//! merge bar fuzzes it too.
//!
//! The models are those of the x86 machines (`q35` and `pc`) whose sections
//! a template is likely to carry: the CPU inventory, the HPET, the ISA DMA
//! and PIT block, the LPC power management, the i8042, the RTC, the SMBus,
//! the Apple SMC, the 16550 UART, the floppy controller, NVMe, AHCI, IDE and
//! virtio-blk.
//!
//! The input: byte 0 picks the model ([`MODELS`], modulo its count), byte 1
//! holds flags, then a two-byte length and that many bytes of section, then
//! up to [`MAX_OPS`] operations of the script. Flag bit 0 takes the section
//! as it is; without it the section is a list of patches (a two-byte
//! offset, a length byte and that many bytes) to what the model itself
//! saves, so the fuzzer starts from a state the model accepts. Flag bit 1,
//! with patches, also cuts or extends the saved state to the length the
//! first two bytes of the section give.
//!
//! The oracle, beyond a panic, a sanitizer report and libFuzzer's limits:
//! a state the model accepts saves, the saved state restores, and saving it
//! again gives the same bytes; a refused state leaves a model that the
//! script can still drive.

use std::io;
use std::sync::Arc;

use parking_lot::Mutex;
use virtio_queue::{Queue, QueueT};

use crate::ahci::Ahci;
use crate::applesmc::AppleSmc;
use crate::chipset::cpu::CpuInventory;
use crate::chipset::hpet::Hpet;
use crate::chipset::isa::IsaDevices;
use crate::chipset::lpc::Lpc;
use crate::chipset::ps2::I8042;
use crate::chipset::rtc::Rtc;
use crate::chipset::smbus::Smbus;
use crate::floppy::{Floppy, FloppyPorts};
use crate::ide::Ide;
use crate::nvme::Nvme;
use crate::serial::{Serial, SerialOut};
use crate::storage_fuzzing::{Input, Interrupts, MemDisk, ReadMode, fill, memory};
use crate::virtio::block::Block;
use crate::{
    BusDevice, GuestMemory, IrqLine, PciDevice, Resettable, Snapshot, VirtioDevice, VirtioInterrupt,
};

/// The operations one input runs at most.
pub const MAX_OPS: usize = 256;

/// The models, in the order byte 0 picks them.
pub const MODELS: [&str; 14] = [
    "cpu",
    "hpet",
    "isa",
    "lpc",
    "i8042",
    "rtc",
    "smbus",
    "applesmc",
    "serial",
    "floppy",
    "nvme",
    "ahci",
    "ide",
    "virtio-blk",
];

/// One model as the script drives it. `space` names a register window:
/// what it means is the model's (port I/O, PCI configuration, a BAR).
trait Model {
    fn state(&mut self) -> &mut dyn Snapshot;
    fn save(&mut self) -> Result<Vec<u8>, crate::DeviceError> {
        self.state().save_state()
    }
    fn load(&mut self, state: &[u8]) -> Result<(), crate::DeviceError> {
        self.state().restore_state(state)
    }
    fn name(&mut self) -> String {
        self.state().state_id()
    }
    fn read(&mut self, space: u8, offset: u16, data: &mut [u8]);
    fn write(&mut self, space: u8, offset: u16, data: &[u8]);
    fn reset(&mut self) {}
    fn advance(&mut self, _ns: u64) {}
    /// Wait for work the model hands to its own threads.
    fn settle(&mut self) {}
}

/// A model on a window of port I/O or MMIO, `mask` the offsets it decodes.
struct Bus<T> {
    device: T,
    mask: u16,
    advance: fn(&mut T, u64),
    reset: fn(&mut T),
}

impl<T: BusDevice + Snapshot> Bus<T> {
    fn new(device: T, mask: u16) -> Self {
        Self {
            device,
            mask,
            advance: |_, _| {},
            reset: |_| {},
        }
    }
}

impl<T: BusDevice + Snapshot> Model for Bus<T> {
    fn state(&mut self) -> &mut dyn Snapshot {
        &mut self.device
    }
    fn read(&mut self, _: u8, offset: u16, data: &mut [u8]) {
        self.device.read(u64::from(offset & self.mask), data);
    }
    fn write(&mut self, _: u8, offset: u16, data: &[u8]) {
        self.device.write(u64::from(offset & self.mask), data);
    }
    fn reset(&mut self) {
        (self.reset)(&mut self.device);
    }
    fn advance(&mut self, ns: u64) {
        (self.advance)(&mut self.device, ns);
    }
}

/// A PCI function: space 0 is its configuration, space 1 its port window
/// (`mask` the offsets, for a function that also decodes fixed ports), and
/// the rest its BARs.
struct Pci<T> {
    device: T,
    mask: u16,
    port: fn(&mut T, bool, u64, &mut [u8]),
    settle: fn(&mut T),
}

impl<T: PciDevice + Snapshot> Pci<T> {
    fn new(device: T) -> Self {
        Self {
            device,
            mask: 0,
            port: |_, _, _, _| {},
            settle: |_| {},
        }
    }

    fn bar(&self, space: u8, offset: u16) -> Option<(u8, u64)> {
        let bars = self.device.bars();
        let bar = bars.get(usize::from(space) % bars.len().max(1))?;
        Some((bar.index, u64::from(offset) % bar.size.max(1)))
    }
}

impl<T: PciDevice + Snapshot> Model for Pci<T> {
    fn state(&mut self) -> &mut dyn Snapshot {
        &mut self.device
    }
    fn read(&mut self, space: u8, offset: u16, data: &mut [u8]) {
        match space % 3 {
            0 => {
                let value = self.device.config_read(usize::from(offset / 4 % 64));
                let bytes = value.to_le_bytes();
                let n = data.len().min(4);
                data[..n].copy_from_slice(&bytes[..n]);
            }
            1 => (self.port)(&mut self.device, false, u64::from(offset & self.mask), data),
            _ => {
                if let Some((bar, at)) = self.bar(space / 3, offset) {
                    self.device.bar_read(bar, at, data);
                }
            }
        }
    }
    fn write(&mut self, space: u8, offset: u16, data: &[u8]) {
        match space % 3 {
            0 => {
                let n = data.len().min(4 - usize::from(offset % 4));
                self.device.config_write(
                    usize::from(offset / 4 % 64),
                    u64::from(offset % 4),
                    &data[..n],
                );
            }
            1 => {
                let mut bytes = data.to_vec();
                (self.port)(
                    &mut self.device,
                    true,
                    u64::from(offset & self.mask),
                    &mut bytes,
                );
            }
            _ => {
                if let Some((bar, at)) = self.bar(space / 3, offset) {
                    self.device.bar_write(bar, at, data);
                }
            }
        }
    }
    fn settle(&mut self) {
        (self.settle)(&mut self.device);
    }
}

/// The port window of a function that also decodes fixed ports.
fn bus_port<T: BusDevice>(device: &mut T, write: bool, offset: u64, data: &mut [u8]) {
    if write {
        device.write(offset, data);
    } else {
        device.read(offset, data);
    }
}

/// The floppy controller: its ports, with the ISA DMA block behind it.
struct FloppyModel {
    controller: Arc<Mutex<Floppy>>,
    ports: FloppyPorts,
    isa: Arc<Mutex<IsaDevices>>,
}

impl Model for FloppyModel {
    fn state(&mut self) -> &mut dyn Snapshot {
        unreachable!("the floppy controller is saved and loaded under its lock")
    }
    fn save(&mut self) -> Result<Vec<u8>, crate::DeviceError> {
        self.controller.lock().save_state()
    }
    fn load(&mut self, state: &[u8]) -> Result<(), crate::DeviceError> {
        self.controller.lock().restore_state(state)
    }
    fn name(&mut self) -> String {
        self.controller.lock().state_id()
    }
    fn read(&mut self, space: u8, offset: u16, data: &mut [u8]) {
        if space.is_multiple_of(2) {
            self.ports.read(u64::from(offset & 7), data);
        } else {
            self.isa.lock().read(u64::from(offset), data);
        }
    }
    fn write(&mut self, space: u8, offset: u16, data: &[u8]) {
        if space.is_multiple_of(2) {
            self.ports.write(u64::from(offset & 7), data);
        } else {
            self.isa.lock().write(u64::from(offset), data);
        }
        self.controller.lock().dma_ready();
    }
    fn reset(&mut self) {
        let _ = self.controller.lock().reset();
    }
    fn advance(&mut self, ns: u64) {
        self.controller.lock().advance(ns);
    }
}

/// The IDE function: spaces 0 to 3 the task files and control ports of
/// its two channels, the rest the PCI function.
struct IdeModel(Pci<Ide>);

impl Model for IdeModel {
    fn state(&mut self) -> &mut dyn Snapshot {
        &mut self.0.device
    }
    fn read(&mut self, space: u8, offset: u16, data: &mut [u8]) {
        let channel = usize::from(space & 1);
        match space % 6 {
            0 | 1 => self
                .0
                .device
                .read_taskfile(channel, u64::from(offset % 8), data),
            2 | 3 => self.0.device.read_control(channel, data),
            _ => self.0.read(space / 6, offset, data),
        }
    }
    fn write(&mut self, space: u8, offset: u16, data: &[u8]) {
        let channel = usize::from(space & 1);
        match space % 6 {
            0 | 1 => self
                .0
                .device
                .write_taskfile(channel, u64::from(offset % 8), data),
            2 | 3 => self.0.device.write_control(channel, data),
            _ => self.0.write(space / 6, offset, data),
        }
    }
    fn reset(&mut self) {
        let _ = self.0.device.reset();
    }
}

/// virtio-blk, activated on one queue: space 0 is its configuration, the
/// others kick a queue.
struct BlockModel {
    block: Block,
}

impl Model for BlockModel {
    fn state(&mut self) -> &mut dyn Snapshot {
        &mut self.block
    }
    fn read(&mut self, space: u8, offset: u16, data: &mut [u8]) {
        if space.is_multiple_of(2) {
            let len = self.block.config_len();
            let at = u64::from(offset) % len.max(1);
            let n = (data.len() as u64).min(len - at.min(len)) as usize;
            self.block.read_config(at, &mut data[..n]);
        } else {
            self.block.queue_notify(u16::from(space >> 1));
        }
    }
    fn write(&mut self, space: u8, offset: u16, data: &[u8]) {
        if space.is_multiple_of(2) {
            let len = self.block.config_len();
            let at = u64::from(offset) % len.max(1);
            let n = (data.len() as u64).min(len - at.min(len)) as usize;
            self.block.write_config(at, &data[..n]);
        } else {
            self.block.queue_notify(u16::from(space >> 1));
        }
    }
    fn reset(&mut self) {
        VirtioDevice::reset(&mut self.block);
    }
}

/// A line that goes nowhere.
fn line() -> Arc<dyn IrqLine> {
    Arc::new(Interrupts::default())
}

/// A disk of `sectors` of 512 bytes with a pattern at its start.
fn disk(sectors: u64, read_only: bool) -> Box<dyn vmlab_disk::DiskImage> {
    MemDisk::new(sectors * 512, read_only, ReadMode::Buffered)
        .with_contents(&[0xa5; 4096])
        .boxed()
}

/// Model `pick`, made as the machine builder makes it and put in a state a
/// guest gets to early: on the guest-memory image `memory`.
fn model(pick: usize, memory: &GuestMemory) -> Box<dyn Model> {
    match MODELS[pick] {
        "cpu" => Box::new(Bus::new(CpuInventory::new(4), 0xf)),
        "hpet" => {
            let mut bus = Bus::new(
                Hpet::new(std::array::from_fn(|_| line()), Arc::new(|_| {})),
                0x7ff,
            );
            bus.advance = Hpet::advance;
            Box::new(bus)
        }
        "isa" => {
            let mut isa = IsaDevices::new();
            isa.set_memory(memory.clone());
            let mut bus = Bus::new(isa, 0xffff);
            bus.advance = IsaDevices::advance;
            Box::new(bus)
        }
        "lpc" => {
            let mut pci = Pci::new(Lpc::new(line(), Arc::new(|_| {})));
            pci.mask = 0x7f;
            pci.port = bus_port::<Lpc>;
            Box::new(LpcModel(pci))
        }
        "i8042" => Box::new(Bus::new(I8042::new(line(), line(), Arc::new(|_| {})), 7)),
        "rtc" => {
            let mut bus = Bus::new(Rtc::new(256 << 20, 1_700_000_000, line()), 7);
            bus.advance = Rtc::advance;
            Box::new(bus)
        }
        "smbus" => {
            let mut pci = Pci::new(Smbus::new("smbus", line()));
            pci.mask = 0x3f;
            pci.port = bus_port::<Smbus>;
            Box::new(pci)
        }
        "applesmc" => {
            let smc = AppleSmc::new(&"x".repeat(64)).expect("a 64-character key");
            let mut bus = Bus::new(smc, 0x3f);
            bus.reset = |smc| {
                let _ = smc.reset();
            };
            Box::new(bus)
        }
        "serial" => {
            let out = SerialOut::new(Box::new(io::sink()));
            let mut bus = Bus::new(Serial::new("serial0", out, line()), 7);
            bus.advance = Serial::advance;
            bus.reset = |serial| {
                let _ = serial.reset();
            };
            Box::new(bus)
        }
        "floppy" => {
            let isa = Arc::new(Mutex::new(IsaDevices::new()));
            isa.lock().set_memory(memory.clone());
            let mut floppy = Floppy::new("floppy", isa.clone(), line());
            floppy
                .insert(0, disk(2880, false))
                .expect("insert a 1.44 MB floppy");
            let controller = Arc::new(Mutex::new(floppy));
            let ports = FloppyPorts::new(controller.clone(), 0);
            Box::new(FloppyModel {
                controller,
                ports,
                isa,
            })
        }
        "nvme" => {
            let interrupts = Arc::new(Interrupts::default());
            let nvme = Nvme::new(
                "nvme",
                memory.clone(),
                interrupts.clone(),
                interrupts,
                disk(2048, false),
                "FUZZ0001",
            )
            .expect("an NVMe controller");
            let mut pci = Pci::new(nvme);
            pci.device.config_write(1, 0, &[6]);
            Box::new(Resetting(pci))
        }
        "ahci" => {
            let interrupts = Arc::new(Interrupts::default());
            let mut hba = Ahci::new("ahci", memory.clone(), interrupts.clone(), interrupts);
            hba.attach_disk(0, disk(2048, false))
                .expect("attach the disk");
            hba.attach_cdrom(1, Some(disk(64, true)))
                .expect("attach the CD-ROM");
            hba.config_write(1, 0, &[6]);
            hba.bar_write(5, 4, &((1u32 << 31) | 2).to_le_bytes());
            hba.bar_write(5, 0x100, &0x1000u32.to_le_bytes());
            hba.bar_write(5, 0x108, &0x1400u32.to_le_bytes());
            hba.bar_write(5, 0x118, &0x11u32.to_le_bytes());
            hba.wait_idle();
            let mut pci = Pci::new(hba);
            pci.settle = |hba| hba.wait_idle();
            Box::new(Resetting(pci))
        }
        "ide" => {
            let mut ide = Ide::new("ide", memory.clone(), [line(), line()]);
            ide.attach_disk(0, 0, disk(2048, false))
                .expect("attach the disk");
            ide.attach_cdrom(0, 1, Some(disk(64, true)))
                .expect("attach the CD-ROM");
            ide.attach_cdrom(1, 0, None)
                .expect("attach the empty CD-ROM");
            ide.config_write(1, 0, &[5]);
            ide.config_write(0x40 / 4, 0, &[0, 0x80, 0, 0x80]);
            Box::new(IdeModel(Pci::new(ide)))
        }
        "virtio-blk" => {
            let mut block = Block::new("virtio-blk", disk(2048, false));
            let features = block.features();
            block.ack_features(features);
            let mut queue = Queue::new(block.queue_max_sizes()[0]).expect("a queue");
            queue.set_size(16);
            queue.set_desc_table_address(Some(0x1000), Some(0));
            queue.set_avail_ring_address(Some(0x2000), Some(0));
            queue.set_used_ring_address(Some(0x3000), Some(0));
            queue.set_ready(true);
            let interrupt: Arc<dyn VirtioInterrupt> = Arc::new(Interrupts::default());
            block
                .activate(memory.clone(), interrupt, vec![queue])
                .expect("activate the block device");
            Box::new(BlockModel { block })
        }
        other => unreachable!("model {other}"),
    }
}

/// The LPC function, whose PCI configuration also holds the PM base.
struct LpcModel(Pci<Lpc>);

impl Model for LpcModel {
    fn state(&mut self) -> &mut dyn Snapshot {
        &mut self.0.device
    }
    fn read(&mut self, space: u8, offset: u16, data: &mut [u8]) {
        self.0.read(space, offset, data);
    }
    fn write(&mut self, space: u8, offset: u16, data: &[u8]) {
        self.0.write(space, offset, data);
    }
    fn advance(&mut self, ns: u64) {
        self.0.device.advance(ns);
    }
}

/// A PCI function with a reset of its own.
struct Resetting<T>(Pci<T>);

impl<T: PciDevice + Snapshot + Resettable> Model for Resetting<T> {
    fn state(&mut self) -> &mut dyn Snapshot {
        &mut self.0.device
    }
    fn read(&mut self, space: u8, offset: u16, data: &mut [u8]) {
        self.0.read(space, offset, data);
    }
    fn write(&mut self, space: u8, offset: u16, data: &[u8]) {
        self.0.write(space, offset, data);
    }
    fn reset(&mut self) {
        let _ = Resettable::reset(&mut self.0.device);
    }
    fn settle(&mut self) {
        self.0.settle();
    }
}

/// Apply `patches` to `out`.
fn patch(out: &mut [u8], mut patches: &[u8]) {
    while let [hi, lo, len, rest @ ..] = patches {
        if out.is_empty() {
            return;
        }
        let at = usize::from(u16::from_be_bytes([*hi, *lo])) % out.len();
        let take = usize::from(*len).min(rest.len());
        for (i, b) in rest[..take].iter().enumerate() {
            if let Some(slot) = out.get_mut(at + i) {
                *slot = *b;
            }
        }
        patches = &rest[take..];
    }
}

/// A state the model accepted saves, restores, and saves the same again.
fn round_trip(model: &mut dyn Model) {
    model.settle();
    let name = model.name();
    let saved = model
        .save()
        .unwrap_or_else(|error| panic!("{name}: save a state it accepted: {error}"));
    if let Err(error) = model.load(&saved) {
        panic!("{name}: restore what it saved: {error}");
    }
    model.settle();
    let again = model
        .save()
        .unwrap_or_else(|error| panic!("{name}: save a state it restored: {error}"));
    assert_eq!(saved, again, "{name}: a restored state saves the same");
}

/// Restore `section` into the model: on success, the round trip.
fn restore(model: &mut dyn Model, section: &[u8]) {
    model.settle();
    if model.load(section).is_ok() {
        round_trip(model);
    }
}

/// Run one input.
pub fn one(data: &[u8]) {
    let mut input = Input::new(data);
    let (Some(pick), Some(flags), Some(len)) = (input.u8(), input.u8(), input.u16()) else {
        return;
    };
    let section = input.up_to(usize::from(len));
    let memory = memory();
    let mut model = model(usize::from(pick) % MODELS.len(), &memory);

    let state = if flags & 1 != 0 {
        section.to_vec()
    } else {
        model.settle();
        let mut saved = model.save().expect("save the made-up state");
        if flags & 2 != 0
            && let [hi, lo, ..] = section
        {
            saved.resize(usize::from(u16::from_be_bytes([*hi, *lo])), 0);
        }
        patch(&mut saved, section);
        saved
    };
    restore(model.as_mut(), &state);

    for _ in 0..MAX_OPS {
        let Some(op) = input.u8() else { break };
        match op % 8 {
            0 | 1 => {
                let (Some(space), Some(offset), Some(pick), Some(value)) =
                    (input.u8(), input.u16(), input.u8(), input.u64())
                else {
                    break;
                };
                let width = Input::width(pick);
                if op % 8 == 0 {
                    model.write(space, offset, &value.to_le_bytes()[..width]);
                } else {
                    let mut bytes = [0; 8];
                    model.read(space, offset, &mut bytes[..width]);
                }
            }
            2 => {
                let (Some(at), Some(len)) = (input.u32(), input.u8()) else {
                    break;
                };
                fill(&memory, at, input.up_to(usize::from(len)));
            }
            3 => {
                let Some(ns) = input.u32() else { break };
                model.advance(u64::from(ns) * 1000);
            }
            4 => model.reset(),
            5 => round_trip(model.as_mut()),
            6 => {
                // Another section, into a model that has run.
                let Some(len) = input.u8() else { break };
                restore(model.as_mut(), input.up_to(usize::from(len)));
            }
            _ => model.settle(),
        }
    }
    model.settle();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apple::agx::fuzzing::Mutator;

    /// An input for model `pick`: its own state with `patches`, then
    /// `script`.
    fn input(pick: usize, flags: u8, section: &[u8], script: &[u8]) -> Vec<u8> {
        let mut data = vec![pick as u8, flags];
        data.extend_from_slice(&(section.len() as u16).to_le_bytes());
        data.extend_from_slice(section);
        data.extend_from_slice(script);
        data
    }

    #[test]
    fn every_model_restores_what_it_saves() {
        let memory = memory();
        for pick in 0..MODELS.len() {
            let mut model = model(pick, &memory);
            round_trip(model.as_mut());
            one(&input(pick, 0, &[], &[5, 7]));
        }
    }

    #[test]
    fn the_models_take_mutated_states_without_a_panic() {
        let mut mutator = Mutator::new(0x2594);
        for round in 0..1400 {
            let pick = round % MODELS.len();
            let mut section = Vec::new();
            for _ in 0..1 + mutator.step() % 4 {
                let pick = mutator.step();
                section.extend_from_slice(&((pick % 1024) as u16).to_be_bytes());
                section.push(1 + (pick >> 32) as u8 % 4);
                for _ in 0..4 {
                    let value = mutator.step();
                    section.push(match value % 4 {
                        0 => 0,
                        1 => 0xff,
                        2 => (value >> 8) as u8 % 8,
                        _ => (value >> 16) as u8,
                    });
                }
            }
            let flags = if round % 5 == 0 { 2 } else { 0 };
            let script = crate::storage_fuzzing::tests::input(&mut mutator, 96);
            one(&input(pick, flags, &section, &script));
        }
    }
}
