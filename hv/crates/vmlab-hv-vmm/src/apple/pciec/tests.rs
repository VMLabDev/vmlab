//! Tests of the idle root port of a type C port's PCIe host against what
//! the 13.5 kernel of macOS reads of it (card #2768, MC6w) and what a
//! PCI driver walks: the capability chain.

use super::*;

fn host() -> (Region, Region, Arc<Mutex<IdleRootPort>>) {
    let host = Arc::new(Mutex::new(IdleRootPort::new("apciec0")));
    let region = |block| Region {
        host: host.clone(),
        block,
    };
    (region(Block::Ecam), region(Block::Port), host)
}

fn read32(region: &mut Region, offset: u64) -> u32 {
    let mut word = [0u8; 4];
    region.read(offset, &mut word);
    u32::from_le_bytes(word)
}

fn write32(region: &mut Region, offset: u64, value: u32) {
    region.write(offset, &value.to_le_bytes());
}

#[test]
fn the_root_port_has_a_pci_express_capability_in_its_chain() {
    let (mut ecam, _, _) = host();
    assert_eq!(read32(&mut ecam, 0), ROOT_PORT_ID);
    assert_eq!(read32(&mut ecam, 8) >> 8, 0x06_0400, "a PCI-to-PCI bridge");
    assert_eq!(read32(&mut ecam, 0xc) >> 16 & 0x7f, 1, "a type 1 header");
    // What the kernel's driver does first: the status says a capability
    // list, and the list holds the PCI Express capability.
    assert_ne!(read32(&mut ecam, 4) & 1 << 20, 0);
    let mut at = (read32(&mut ecam, 0x34) & 0xfc) as u64;
    let mut chain = Vec::new();
    while at != 0 {
        let word = read32(&mut ecam, at);
        chain.push((at as usize, word & 0xff));
        at = u64::from(word >> 8 & 0xfc);
        assert!(chain.len() < 8, "the chain ends");
    }
    assert_eq!(chain, [(PM_CAP, 0x01), (MSI_CAP, 0x05), (PCIE_CAP, 0x10)]);
    let pcie = PCIE_CAP as u64;
    // Version 2, a root port.
    assert_eq!(read32(&mut ecam, pcie) >> 16, 0x42);
    assert_eq!(read32(&mut ecam, pcie + 0xc), LINK_CAPABILITIES);
    assert_eq!(read32(&mut ecam, pcie + 0x24), DEVICE_CAPABILITIES_2);
    // The extended list: advanced error reporting alone.
    let aer = read32(&mut ecam, AER_CAP as u64);
    assert_eq!(aer & 0xffff, 0x0001);
    assert_eq!(aer >> 20, 0, "the last one");
    // A byte read takes its byte of the dword.
    let mut byte = [0u8; 1];
    ecam.read(0x34, &mut byte);
    assert_eq!(byte[0], PM_CAP as u8);
}

#[test]
fn the_link_is_down_and_a_status_keeps_no_write() {
    let (mut ecam, _, _) = host();
    let pcie = PCIE_CAP as u64;
    // The control half of the link keeps a write, the status half reads
    // 0: no training, no data link.
    write32(&mut ecam, pcie + 0x10, 0xffff_ffff);
    assert_eq!(read32(&mut ecam, pcie + 0x10), 0x0000_ffff);
    // The device's and the root's status, and the error status words.
    write32(&mut ecam, pcie + 0x08, 0xffff_0000);
    assert_eq!(read32(&mut ecam, pcie + 0x08), 0);
    write32(&mut ecam, pcie + 0x20, 0xffff_ffff);
    assert_eq!(read32(&mut ecam, pcie + 0x20), 0);
    for status in [0x04, 0x10, 0x30] {
        write32(&mut ecam, AER_CAP as u64 + status, 0xffff_ffff);
        assert_eq!(read32(&mut ecam, AER_CAP as u64 + status), 0);
    }
    // The masks of the error reporting keep a write.
    write32(&mut ecam, AER_CAP as u64 + 0x08, 0x0010_0000);
    assert_eq!(read32(&mut ecam, AER_CAP as u64 + 0x08), 0x0010_0000);
    // The bus numbers and the command, as a PCI driver sets them.
    write32(&mut ecam, 0x18, 0x00ff_0100);
    assert_eq!(read32(&mut ecam, 0x18), 0x00ff_0100);
    write32(&mut ecam, 0x04, 0x0000_0007);
    assert_eq!(read32(&mut ecam, 0x04), 0x0010_0007);
    // The identity keeps no write.
    write32(&mut ecam, 0, 0);
    assert_eq!(read32(&mut ecam, 0), ROOT_PORT_ID);
}

#[test]
fn every_other_function_of_the_ecam_reads_all_ones() {
    let (mut ecam, _, _) = host();
    // Function 1 of device 0, device 1, and device 0 of bus 1.
    for offset in [0x1000, 0x8000, 0x10_0000, ECAM_SIZE - 4] {
        assert_eq!(read32(&mut ecam, offset), u32::MAX, "{offset:#x}");
        write32(&mut ecam, offset, 0);
        assert_eq!(read32(&mut ecam, offset), u32::MAX);
    }
}

#[test]
fn the_port_block_keeps_its_words_and_has_no_event() {
    let (_, mut port, _) = host();
    // Words the kernel writes and reads back before the configuration
    // space (a trace: 0x800, 0x814).
    for offset in [0x80, 0x104, 0x800, 0x814, 0x828, PORT_SIZE - 4] {
        assert_eq!(read32(&mut port, offset), 0);
        write32(&mut port, offset, 0x8000_0001);
        assert_eq!(read32(&mut port, offset), 0x8000_0001, "{offset:#x}");
    }
    write32(&mut port, PORT_EVENTS as u64, 0xffff_ffff);
    assert_eq!(read32(&mut port, PORT_EVENTS as u64), 0);
    // A byte write changes its byte.
    port.write(0x801, &[0x12]);
    assert_eq!(read32(&mut port, 0x800), 0x8000_1201);
}

#[test]
fn a_snapshot_keeps_the_words_and_a_reset_clears_them() {
    let (mut ecam, mut port, host) = host();
    write32(&mut ecam, 0x18, 0x0003_0100);
    write32(&mut port, 0x800, 1);
    let saved = host.lock().save_state().unwrap();
    assert_eq!(host.lock().state_id(), "apple/apciec0");
    host.lock().reset().unwrap();
    assert_eq!(read32(&mut ecam, 0x18), 0);
    assert_eq!(read32(&mut port, 0x800), 0);
    assert_ne!(read32(&mut ecam, 4) & 1 << 20, 0, "the capabilities stay");
    host.lock().restore_state(&saved).unwrap();
    assert_eq!(read32(&mut ecam, 0x18), 0x0003_0100);
    assert_eq!(read32(&mut port, 0x800), 1);
    // A state of another shape is refused.
    assert!(
        host.lock()
            .restore_state(b"{\"regs\":[[3,1]],\"config\":[]}")
            .is_err()
    );
    assert!(host.lock().restore_state(b"nothing").is_err());
}
