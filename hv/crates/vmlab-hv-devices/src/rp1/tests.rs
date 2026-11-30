//! RP1 as the drivers of RU6 drive it: the function's identity and its
//! BARs, the chip ID, the MSI-X path of an interrupt through `MSIX_CFG`,
//! the level interrupt's acknowledge, and the T2 files of the clocks and
//! the GPIO banks.

use std::sync::Arc;

use parking_lot::Mutex;

use super::*;

#[derive(Default)]
struct Messages(Mutex<Vec<MsiMessage>>);

impl MsiSink for Messages {
    fn signal(&self, msg: MsiMessage) {
        self.0.lock().push(msg);
    }
}

impl Messages {
    fn take(&self) -> Vec<u32> {
        self.0.lock().drain(..).map(|m| m.data).collect()
    }
}

fn rp1() -> (Rp1, Arc<Messages>) {
    let messages = Arc::new(Messages::default());
    (Rp1::new(messages.clone()), messages)
}

fn read(rp1: &mut Rp1, bar: u8, offset: u64) -> u32 {
    let mut data = [0; 4];
    rp1.bar_read(bar, offset, &mut data);
    u32::from_le_bytes(data)
}

fn write(rp1: &mut Rp1, bar: u8, offset: u64, value: u32) {
    rp1.bar_write(bar, offset, &value.to_le_bytes());
}

const APBS: u64 = map::PCIE_APBS;
const SET: u64 = 0x800;
const CLR: u64 = 0xc00;

/// MSI-X on, with vector `n` at the MIP's address and its data `n`,
/// unmasked.
fn enable(rp1: &mut Rp1, vectors: &[usize]) {
    rp1.config_write(cfg::MSIX_CAP / 4, 2, &0x8000u16.to_le_bytes());
    for &n in vectors {
        let at = MSIX_TABLE + 16 * n as u64;
        write(rp1, 0, at, 0xffff_f000);
        write(rp1, 0, at + 4, 0xff);
        write(rp1, 0, at + 8, n as u32);
        write(rp1, 0, at + 12, 0);
    }
}

#[test]
fn rp1_is_one_function_with_msi_x_and_three_bars() {
    let (mut rp1, _) = rp1();
    assert_eq!(rp1.config_read(0), 0x0001_1de4);
    assert_eq!(rp1.config_read(2), 0x0200_0002);
    // The capability chain: power management, MSI-X with 64 vectors in
    // BAR 0, PCI Express endpoint at 5.0 GT/s x4.
    assert_eq!(rp1.config_read(13), 0x40);
    assert_eq!(rp1.config_read(0x40 / 4) & 0xffff, 0x5001);
    let msix = rp1.config_read(0x50 / 4);
    assert_eq!(msix & 0xffff, 0x7011);
    assert_eq!(msix >> 16 & 0x7ff, 63);
    assert_eq!(rp1.config_read(0x54 / 4), 0);
    assert_eq!(rp1.config_read(0x58 / 4), 0x2000);
    assert_eq!(rp1.config_read(0x70 / 4) & 0xf0ff, 0x0010);
    assert_eq!(rp1.config_read(0x80 / 4) >> 16 & 0x3ff, 0x42);
    let bars: Vec<_> = rp1.bars().iter().map(|b| (b.index, b.size)).collect();
    assert_eq!(bars, [(0, 0x4000), (1, 0x40_0000), (2, 0x1_0000)]);
    // What the driver reads first: a C0 RP1 on an ASIC.
    assert_eq!(read(&mut rp1, 1, 0), CHIP_ID);
    assert_eq!(read(&mut rp1, 1, 4) & PLATFORM_ASIC, PLATFORM_ASIC);
    // The IDs are read only; command keeps memory and bus master.
    rp1.config_write(0, 0, &[0, 0, 0, 0]);
    assert_eq!(rp1.config_read(0), ID);
    rp1.config_write(1, 0, &[0x06, 0]);
    assert_eq!(rp1.config_read(1) & 0xffff, 0x06);
}

#[test]
fn an_edge_interrupt_signals_its_vector_at_each_rising_edge_once_enabled() {
    let (mut rp1, messages) = rp1();
    let line = rp1.interrupts().line(31);
    enable(&mut rp1, &[31]);
    // Not enabled in MSIX_CFG: nothing.
    line.set_level(true);
    line.set_level(false);
    assert!(messages.take().is_empty());
    write(&mut rp1, 1, APBS + SET + 8 + 4 * 31, MSIX_CFG_ENABLE);
    assert_eq!(read(&mut rp1, 1, APBS + 8 + 4 * 31), MSIX_CFG_ENABLE);
    line.set_level(true);
    line.set_level(true);
    assert_eq!(messages.take(), [31]);
    assert_eq!(read(&mut rp1, 1, APBS + 0x108), 1 << 31);
    line.set_level(false);
    line.set_level(true);
    assert_eq!(messages.take(), [31]);
    // Cleared through the clear alias: silent again.
    write(&mut rp1, 1, APBS + CLR + 8 + 4 * 31, MSIX_CFG_ENABLE);
    line.set_level(false);
    line.set_level(true);
    assert!(messages.take().is_empty());
}

#[test]
fn a_level_interrupt_signals_again_only_after_its_acknowledge() {
    let (mut rp1, messages) = rp1();
    let line = rp1.interrupts().line(6);
    enable(&mut rp1, &[6]);
    write(
        &mut rp1,
        1,
        APBS + SET + 8 + 4 * 6,
        MSIX_CFG_IACK_EN | MSIX_CFG_ENABLE,
    );
    line.set_level(true);
    assert_eq!(messages.take(), [6]);
    line.set_level(false);
    line.set_level(true);
    assert!(messages.take().is_empty(), "it waits for its IACK");
    // The acknowledge with the line still high: one more message, and the
    // bit is not kept.
    write(&mut rp1, 1, APBS + SET + 8 + 4 * 6, MSIX_CFG_IACK);
    assert_eq!(messages.take(), [6]);
    assert_eq!(
        read(&mut rp1, 1, APBS + 8 + 4 * 6),
        MSIX_CFG_IACK_EN | MSIX_CFG_ENABLE
    );
    // Acknowledged with the line low: nothing until it rises.
    line.set_level(false);
    write(&mut rp1, 1, APBS + SET + 8 + 4 * 6, MSIX_CFG_IACK);
    assert!(messages.take().is_empty());
    line.set_level(true);
    assert_eq!(messages.take(), [6]);
}

#[test]
fn a_masked_vector_is_pending_until_it_is_unmasked() {
    let (mut rp1, messages) = rp1();
    let line = rp1.interrupts().line(2);
    enable(&mut rp1, &[2]);
    write(&mut rp1, 1, APBS + 8 + 4 * 2, MSIX_CFG_ENABLE);
    write(&mut rp1, 0, MSIX_TABLE + 16 * 2 + 12, 1);
    line.set_level(true);
    assert!(messages.take().is_empty());
    assert_eq!(read(&mut rp1, 0, MSIX_PBA), 1 << 2);
    write(&mut rp1, 0, MSIX_TABLE + 16 * 2 + 12, 0);
    assert_eq!(messages.take(), [2]);
    assert_eq!(read(&mut rp1, 0, MSIX_PBA), 0);
    // The function mask holds every vector.
    rp1.config_write(cfg::MSIX_CAP / 4, 2, &0xc000u16.to_le_bytes());
    line.set_level(false);
    line.set_level(true);
    assert!(messages.take().is_empty());
    rp1.config_write(cfg::MSIX_CAP / 4, 2, &0x8000u16.to_le_bytes());
    assert_eq!(messages.take(), [2]);
    // A reset masks the table again and forgets the configuration.
    rp1.reset().unwrap();
    assert_eq!(read(&mut rp1, 0, MSIX_TABLE + 16 * 2 + 12), 1);
    assert_eq!(read(&mut rp1, 1, APBS + 8 + 4 * 2), 0);
}

#[test]
fn the_clocks_lock_their_plls_and_finish_each_count() {
    let (mut rp1, _) = rp1();
    let clocks = map::CLOCKS;
    // pll_sys: CS locked even after the driver's reset of it.
    write(&mut rp1, 1, clocks + 0x8000, 1);
    assert_eq!(read(&mut rp1, 1, clocks + 0x8000), 1 << 31 | 1);
    // Its primary divider is not 0 at power-on; its secondary one is
    // implemented.
    let prim = read(&mut rp1, 1, clocks + 0x8010);
    assert_ne!(prim >> 16 & 7, 0);
    assert_ne!(prim >> 12 & 7, 0);
    assert_ne!(read(&mut rp1, 1, clocks + 0x8014) & 1 << 31, 0);
    assert_ne!(read(&mut rp1, 1, clocks + 0xc018) & 1 << 31, 0);
    // Each frequency counter is idle and done.
    for counter in 0..8 {
        let status = read(&mut rp1, 1, clocks + 0x234 + 0x20 * counter);
        assert_eq!(status & (1 << 8 | 1 << 4), 1 << 4);
    }
    // A clock's control and divider are kept.
    write(&mut rp1, 1, clocks + 0x14, 1 << 11 | 2);
    write(&mut rp1, 1, clocks + 0x18, 5);
    assert_eq!(read(&mut rp1, 1, clocks + 0x14), 1 << 11 | 2);
    assert_eq!(read(&mut rp1, 1, clocks + 0x18), 5);
}

#[test]
fn the_gpio_banks_keep_functions_and_read_outputs_through_their_aliases() {
    let (mut rp1, _) = rp1();
    let gpio = map::GPIO;
    let rio = map::GPIO + 0x1_0000;
    // GPIO 14's control (bank 0): its function kept, its status 0.
    write(&mut rp1, 1, gpio + 14 * 8 + 4, 0x4);
    assert_eq!(read(&mut rp1, 1, gpio + 14 * 8 + 4), 0x4);
    assert_eq!(read(&mut rp1, 1, gpio + 14 * 8), 0);
    // Pin 3 an output through the set alias, driven high; pin 4 an input.
    write(&mut rp1, 1, rio + 0x2000 + 0x4, 1 << 3);
    write(&mut rp1, 1, rio + 0x2000, 1 << 3 | 1 << 4);
    assert_eq!(read(&mut rp1, 1, rio + 0x8), 1 << 3);
    write(&mut rp1, 1, rio + 0x3000, 1 << 3);
    assert_eq!(read(&mut rp1, 1, rio + 0x8), 0);
    write(&mut rp1, 1, rio + 0x1000, 1 << 3);
    assert_eq!(read(&mut rp1, 1, rio), 1 << 3 | 1 << 4);
    // The third bank's pads.
    write(&mut rp1, 1, map::GPIO + 0x2_8000 + 4, 0x56);
    assert_eq!(read(&mut rp1, 1, map::GPIO + 0x2_8000 + 4), 0x56);
    // The interrupt enable of a bank is kept, its status reads 0.
    write(&mut rp1, 1, gpio + 0x11c, 1 << 14);
    assert_eq!(read(&mut rp1, 1, gpio + 0x11c), 1 << 14);
    assert_eq!(read(&mut rp1, 1, gpio + 0x124), 0);
    // A block that is not modelled reads 0 (T3).
    assert_eq!(read(&mut rp1, 1, 0x10_0000), 0);
    assert_eq!(read(&mut rp1, 2, 0), 0);
}

/// A register file that records the offsets it is given.
#[derive(Default)]
struct Probe(Vec<(u64, u32)>);

impl BusDevice for Probe {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        put(offset, 0x5a5a_0000 | offset as u32, data);
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        self.0.push((offset, take(offset, data)));
    }
}

/// RC16: a peripheral attached to BAR 1 gets the accesses of its range at
/// its own offsets; the rest of BAR 1 stays RP1's.
#[test]
fn an_attached_peripheral_takes_its_range_of_bar_1() {
    let (mut rp1, _) = rp1();
    let gem = Arc::new(Mutex::new(Probe::default()));
    rp1.attach(map::ETH, 0x4000, gem.clone());
    assert_eq!(read(&mut rp1, 1, map::ETH + 0xfc), 0x5a5a_00fc);
    write(&mut rp1, 1, map::ETH + 0x8, 7);
    assert_eq!(gem.lock().0, vec![(0x8, 7)]);
    // Past its end, and RP1's own registers, are not its.
    assert_eq!(read(&mut rp1, 1, map::ETH + 0x4000), 0);
    assert_eq!(read(&mut rp1, 1, map::SYSINFO), CHIP_ID);
    // An attached peripheral's interrupt is the vector of its number.
    let (mut rp1, messages) = self::rp1();
    enable(&mut rp1, &[irq::ETH]);
    write(
        &mut rp1,
        1,
        APBS + 8 + 4 * irq::ETH as u64,
        MSIX_CFG_ENABLE | MSIX_CFG_IACK_EN,
    );
    rp1.interrupts().line(irq::ETH).set_level(true);
    assert_eq!(messages.take(), vec![irq::ETH as u32]);
}

/// RC16: RP1's bus masters reach RAM at its own address and at PCI
/// 0x10_0000_0000, the same bytes.
#[test]
fn rp1_dma_reaches_ram_at_0_and_at_its_pci_address() {
    use vm_memory::{Bytes, GuestAddress};
    let ram = crate::GuestMemory::from_ranges(&[(GuestAddress(0), 0x10000)]).unwrap();
    let dma = dma_memory(&ram);
    dma.write_obj(0x1234_5678u32, GuestAddress(RAM_ON_PCI + 0x100))
        .unwrap();
    assert_eq!(
        ram.read_obj::<u32>(GuestAddress(0x100)).unwrap(),
        0x1234_5678
    );
    assert_eq!(
        dma.read_obj::<u32>(GuestAddress(0x100)).unwrap(),
        0x1234_5678
    );
    assert!(dma.read_obj::<u32>(GuestAddress(0x10000)).is_err());
    assert!(
        dma.read_obj::<u32>(GuestAddress(RAM_ON_PCI + 0x10000))
            .is_err()
    );
}

/// RG7 (card RC17): RP1's configuration space, its MSI-X table, what is
/// pending and what waits for an acknowledge, and its clocks and banks come
/// back in a new function; nothing is signalled at the restore, and the
/// held message goes at the unmask as before the save.
#[test]
fn rp1_comes_back_from_a_snapshot_with_its_interrupts_and_files() {
    use crate::Snapshot;
    let (mut rp1, messages) = rp1();
    let line = rp1.interrupts().line(2);
    enable(&mut rp1, &[2, 6]);
    write(&mut rp1, 1, APBS + 8 + 4 * 2, MSIX_CFG_ENABLE);
    write(&mut rp1, 0, MSIX_TABLE + 16 * 2 + 12, 1);
    line.set_level(true);
    assert!(messages.take().is_empty());
    write(&mut rp1, 1, map::CLOCKS + 0x18, 5);
    write(&mut rp1, 1, map::GPIO + 0x4, 0x15);
    rp1.config_write(1, 0, &0x0006u16.to_le_bytes());
    let saved = rp1.save_state().unwrap();
    assert_eq!(rp1.state_id(), "raspi/rp1");

    let (mut back, messages) = self::rp1();
    back.restore_state(&saved).unwrap();
    assert!(messages.take().is_empty(), "a restore signals nothing");
    assert_eq!(back.config_read(1) & 0xffff, 0x0006);
    assert_eq!(read(&mut back, 0, MSIX_PBA), 1 << 2);
    assert_eq!(read(&mut back, 1, APBS + 8 + 4 * 2), MSIX_CFG_ENABLE);
    assert_eq!(read(&mut back, 1, APBS + 0x108), 1 << 2, "the line's level");
    assert_eq!(read(&mut back, 1, map::CLOCKS + 0x18), 5);
    assert_eq!(read(&mut back, 1, map::GPIO + 0x4), 0x15);
    write(&mut back, 0, MSIX_TABLE + 16 * 2 + 12, 0);
    assert_eq!(messages.take(), [2]);
    // Another device's section is refused.
    let mut other = saved.clone();
    other[0] ^= 1;
    assert!(back.restore_state(&other).is_err());
}
