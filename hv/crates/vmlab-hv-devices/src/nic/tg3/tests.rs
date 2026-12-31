//! P3 tests of the BCM57762 at its guest interface, against what Linux's
//! `tg3` programs and reads (the sources of the module header).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use parking_lot::Mutex;
use vm_memory::{Bytes, GuestAddress};

use super::*;
use crate::nic::phy::{BMSR_AN_COMPLETE, BMSR_LINK};

const MAC: [u8; 6] = [0x52, 0x54, 0x00, 0x21, 0x84, 0x01];
const PEER: [u8; 6] = [0x52, 0x54, 0x00, 0x00, 0x00, 0x99];
const STATUS: u64 = 0x1000;
const TX_RING: u64 = 0x1_0000;
const STD_RING: u64 = 0x2_0000;
const RET_RING: u64 = 0x3_0000;
const BUFFERS: u64 = 0x4_0000;
const MSI_ADDRESS: u64 = 0xffff_f000;

#[derive(Default)]
struct Line(AtomicBool);

impl IrqLine for Line {
    fn set_level(&self, high: bool) {
        self.0.store(high, Ordering::SeqCst);
    }
}

#[derive(Default)]
struct Messages(Mutex<Vec<MsiMessage>>);

impl MsiSink for Messages {
    fn signal(&self, msg: MsiMessage) {
        self.0.lock().push(msg);
    }
}

struct Nic {
    dev: Tg3,
    mem: GuestMemory,
    line: Arc<Line>,
    msi: Arc<Messages>,
}

impl Nic {
    fn new() -> Self {
        let mem = GuestMemory::from_ranges(&[(GuestAddress(0), 1 << 20)]).unwrap();
        let line = Arc::new(Line::default());
        let msi = Arc::new(Messages::default());
        let mut dev = Tg3::new("tg3", MAC, mem.clone(), line.clone(), msi.clone()).unwrap();
        dev.config_write(1, 0, &[0x06]); // memory, bus master
        dev.link_changed(true);
        Self {
            dev,
            mem,
            line,
            msi,
        }
    }

    fn read(&mut self, offset: usize) -> u32 {
        let mut data = [0; 4];
        self.dev.bar_read(0, offset as u64, &mut data);
        u32::from_le_bytes(data)
    }

    fn write(&mut self, offset: usize, value: u32) {
        self.dev.bar_write(0, offset as u64, &value.to_le_bytes());
    }

    /// `tg3_read_mem` through the memory window pair of the BAR.
    fn read_mem(&mut self, address: u32) -> u32 {
        self.write(0x7c, address);
        self.read(0x84)
    }

    /// `tg3_write_mem`.
    fn write_mem(&mut self, address: u32, value: u32) {
        self.write(0x7c, address);
        self.write(0x84, value);
    }

    fn mdio(&mut self, reg: u32, write: Option<u16>) -> u16 {
        let command = match write {
            Some(value) => MI_COM_CMD_WRITE | u32::from(value),
            None => MI_COM_CMD_READ,
        };
        self.write(MAC_MI_COM, 1 << 21 | reg << 16 | command | MI_COM_BUSY);
        let result = self.read(MAC_MI_COM);
        assert_eq!(result & MI_COM_BUSY, 0, "the command is done at once");
        result as u16
    }

    /// What `tg3_reset_hw` and `tg3_rings_reset` set up, in short.
    fn rings(&mut self) {
        self.write(HOSTCC_STATUS_BLK_HOST_ADDR, 0);
        self.write(HOSTCC_STATUS_BLK_HOST_ADDR + 4, STATUS as u32);
        self.write(HOSTCC_MODE, HOSTCC_MODE_ENABLE);
        self.write_mem(SRAM_SEND_RCB as u32, 0);
        self.write_mem(SRAM_SEND_RCB as u32 + 4, TX_RING as u32);
        self.write_mem(SRAM_SEND_RCB as u32 + 8, 512 << 16);
        self.write_mem(SRAM_RCV_RET_RCB as u32, 0);
        self.write_mem(SRAM_RCV_RET_RCB as u32 + 4, RET_RING as u32);
        self.write_mem(SRAM_RCV_RET_RCB as u32 + 8, 512 << 16);
        self.write(RCVDBDI_STD_BD, 0);
        self.write(RCVDBDI_STD_BD + 4, STD_RING as u32);
        self.write(RCVDBDI_STD_BD + 8, 512 << 16 | 1536 << 2);
        for i in 0..8u64 {
            let mut desc = [0u8; 32];
            desc[4..8].copy_from_slice(&((BUFFERS + i * 0x800) as u32).to_le_bytes());
            desc[8..12].copy_from_slice(&1536u32.to_le_bytes());
            desc[12..16].copy_from_slice(&RXD_FLAG_END.to_le_bytes());
            desc[28..32].copy_from_slice(&(0x1_0000 | i as u32).to_le_bytes());
            self.mem
                .write_slice(&desc, GuestAddress(STD_RING + i * 32))
                .unwrap();
        }
        self.write(STD_PROD_MBOX, 8);
        self.write(MAC_ADDR_0_HIGH, u32::from(MAC[0]) << 8 | u32::from(MAC[1]));
        self.write(
            MAC_ADDR_0_HIGH + 4,
            u32::from_be_bytes([MAC[2], MAC[3], MAC[4], MAC[5]]),
        );
        self.write(MAC_RX_MODE, RX_MODE_ENABLE);
    }

    fn status(&self) -> [u32; 5] {
        let mut block = [0u8; 20];
        self.mem
            .read_slice(&mut block, GuestAddress(STATUS))
            .unwrap();
        std::array::from_fn(|i| u32::from_le_bytes(block[i * 4..i * 4 + 4].try_into().unwrap()))
    }

    fn put_tx(&self, index: u64, buffer: u64, length: usize, flags: u32, tag: u32) {
        let mut desc = [0u8; 16];
        desc[4..8].copy_from_slice(&(buffer as u32).to_le_bytes());
        desc[8..12].copy_from_slice(&((length as u32) << 16 | flags).to_le_bytes());
        desc[12..16].copy_from_slice(&tag.to_le_bytes());
        self.mem
            .write_slice(&desc, GuestAddress(TX_RING + index * 16))
            .unwrap();
    }

    fn ret_desc(&self, index: u64) -> [u32; 8] {
        let mut desc = [0u8; 32];
        self.mem
            .read_slice(&mut desc, GuestAddress(RET_RING + index * 32))
            .unwrap();
        std::array::from_fn(|i| u32::from_le_bytes(desc[i * 4..i * 4 + 4].try_into().unwrap()))
    }

    fn enable_msi(&mut self) {
        self.dev
            .config_write(MSI_CAP / 4 + 1, 0, &(MSI_ADDRESS as u32).to_le_bytes());
        self.dev.config_write(MSI_CAP / 4 + 2, 0, &[0; 4]);
        self.dev.config_write(MSI_CAP / 4 + 3, 0, &[7, 0]);
        self.dev.config_write(MSI_CAP / 4, 2, &[1]);
        self.write(MSGINT_MODE, MSGINT_MODE_ENABLE);
    }

    fn messages(&self) -> usize {
        std::mem::take(&mut *self.msi.0.lock()).len()
    }
}

/// An IPv4 TCP frame from the peer to `dst` with `payload`.
fn tcp_frame(src: [u8; 6], dst: [u8; 6], payload: &[u8], flags: u8) -> Vec<u8> {
    let mut f = Vec::new();
    f.extend_from_slice(&dst);
    f.extend_from_slice(&src);
    f.extend_from_slice(&[0x08, 0x00]);
    let total = (20 + 20 + payload.len()) as u16;
    f.extend_from_slice(&[0x45, 0, 0, 0, 0x12, 0x34, 0x40, 0, 64, 6, 0, 0]);
    f[16..18].copy_from_slice(&total.to_be_bytes());
    f.extend_from_slice(&[10, 0, 0, 1, 10, 0, 0, 2]);
    f.extend_from_slice(&[0x30, 0x39, 0x00, 0x50]);
    f.extend_from_slice(&1000u32.to_be_bytes());
    f.extend_from_slice(&0u32.to_be_bytes());
    f.extend_from_slice(&[0x50, flags, 0xff, 0xff, 0, 0, 0, 0]);
    f.extend_from_slice(payload);
    f
}

fn checksums_verify(frame: &[u8]) -> bool {
    let (flags, csum) = receive_checksums(frame);
    flags & (RXD_FLAG_IP_CSUM | RXD_FLAG_TCPUDP_CSUM) == RXD_FLAG_IP_CSUM | RXD_FLAG_TCPUDP_CSUM
        && csum == 0xffff_ffff
}

#[test]
fn identity_is_a_57766_that_the_driver_finds_through_the_product_id_register() {
    let mut nic = Nic::new();
    assert_eq!(nic.dev.config_read(0), 0x1682_14e4);
    assert_eq!(
        nic.dev.config_read(2) >> 8,
        0x02_0000,
        "an Ethernet controller"
    );
    // tg3_detect_asic_rev: MISC_HOST_CTRL's revision is "use the product ID".
    assert_eq!(nic.dev.config_read(MISC_HOST_CTRL / 4) >> 28, 0xf);
    assert_eq!(nic.dev.config_read(0xfc / 4), CHIP_REV_ID);
    assert_eq!(CHIP_REV_ID >> 12, 0x57766);
    // The capability list: PM, MSI (64-bit), PCI Express, nothing else.
    let mut caps = Vec::new();
    let mut at = nic.dev.config_read(0x34 / 4) as usize & 0xff;
    while at != 0 {
        let header = nic.dev.config_read(at / 4);
        caps.push((at, header & 0xff));
        at = (header >> 8) as usize & 0xff;
    }
    assert_eq!(caps, vec![(0x48, 1), (0x58, 5), (0xac, 0x10)]);
    assert_ne!(nic.dev.config_read(0x58 / 4) & 0x0080_0000, 0, "64-bit MSI");
    // The revision field is read-only; the low half is the driver's.
    nic.dev
        .config_write(MISC_HOST_CTRL / 4, 0, &0x0000_0302u32.to_le_bytes());
    assert_eq!(nic.dev.config_read(MISC_HOST_CTRL / 4), 0xf000_0302);
    // The BAR's first 256 bytes are the configuration space.
    assert_eq!(nic.read(0), 0x1682_14e4);
    assert_eq!(nic.read(MISC_HOST_CTRL), 0xf000_0302);
    assert_eq!(
        nic.dev.bars(),
        vec![BarInfo {
            index: 0,
            size: 64 << 10,
            kind: BarKind::Mmio64 {
                prefetchable: false
            }
        }]
    );
}

#[test]
fn a_core_reset_runs_the_boot_code_and_the_nvram_is_absent() {
    let mut nic = Nic::new();
    nic.write_mem(SRAM_FIRMWARE_MBOX as u32, FIRMWARE_MBOX_MAGIC1);
    nic.write(HOSTCC_MODE, HOSTCC_MODE_ENABLE);
    nic.write(GRC_MISC_CFG, GRC_MISC_CFG_CORECLK_RESET | 1 << 29);
    // tg3_poll_fw waits for the inverted magic.
    assert_eq!(
        nic.read_mem(SRAM_FIRMWARE_MBOX as u32),
        !FIRMWARE_MBOX_MAGIC1
    );
    assert_eq!(nic.read(HOSTCC_MODE), 0, "the blocks are reset");
    assert_eq!(nic.read(GRC_MISC_CFG) & GRC_MISC_CFG_CORECLK_RESET, 0);
    assert_eq!(nic.read(MAC_ADDR_0_HIGH), 0x5254);
    assert_eq!(nic.read(MAC_ADDR_0_HIGH + 4), 0x0021_8401);
    // tg3_power_down_prepare waits for it in the ASF status word too (card
    // #3277, G1703).
    assert_eq!(
        nic.read_mem(SRAM_ASF_STATUS_MBOX as u32),
        !FIRMWARE_MBOX_MAGIC1
    );
    // tg3_nvram_lock: the arbiter grants at once, and lets go.
    nic.write(NVRAM_SWARB, SWARB_REQ_SET1);
    assert_ne!(nic.read(NVRAM_SWARB) & SWARB_GNT1, 0);
    nic.write(NVRAM_SWARB, 1 << 5);
    assert_eq!(nic.read(NVRAM_SWARB) & SWARB_GNT1, 0);
    // tg3_nvram_lock's kind for the CPMU: a request bit is granted at once
    // and goes with a write of the grant (card #3277, G1702).
    nic.write(CPMU_MUTEX_REQ, 1 << 12);
    assert_eq!(nic.read(CPMU_MUTEX_GNT), 1 << 12);
    nic.write(CPMU_MUTEX_GNT, 1 << 12);
    assert_eq!(nic.read(CPMU_MUTEX_GNT), 0);
    // tg3_get_57780_nvram_info takes the default case: NO_NVRAM.
    assert_eq!(nic.read(0x7014) & 0x03c0_0003, 0x0300_0000);
    // tg3_validate_rxcpu_state: the boot code waits in its service loop.
    assert_eq!(nic.read(RX_CPU_HWBKPT), 0x51);
    // A block's enable bit reads back as written (tg3_stop_block polls it).
    nic.write(0x1400, 2);
    assert_eq!(nic.read(0x1400), 2);
    nic.write(0x1400, 0);
    assert_eq!(nic.read(0x1400), 0);
}

#[test]
fn the_phy_is_a_bcm57765_whose_link_follows_the_switch() {
    let mut nic = Nic::new();
    let id = u32::from(nic.mdio(2, None)) << 10 & 0x03ff_fc00
        | (u32::from(nic.mdio(3, None)) & 0xfc00) << 16
        | u32::from(nic.mdio(3, None)) & 0x3ff;
    assert_eq!(id, 0x5c0d_8a40, "TG3_PHY_ID_BCM57765");
    assert_eq!(nic.mdio(1, None) & 0x24, 0x24, "link and negotiation done");
    assert_eq!(nic.mdio(0x19, None) & 0x0700, 0x0700, "1000 full duplex");
    assert_ne!(nic.mdio(0x1a, None) & 2, 0, "the link change is latched");
    assert_eq!(nic.mdio(0x1a, None), 0, "and the read cleared it");
    nic.mdio(4, Some(0x0de1));
    assert_eq!(nic.mdio(4, None), 0x0de1);
    nic.mdio(0, Some(0x8000));
    assert_eq!(nic.mdio(0, None) & 0x8000, 0, "the reset clears itself");
    assert_eq!(nic.mdio(4, None), 0x01e1);
    assert_eq!(nic.mdio(2, None), 0x0362, "and keeps the identifier");
    // An auxiliary control shadow reads back through its read select.
    nic.mdio(0x18, Some(0x0c00 | 0x8000 | 7));
    nic.mdio(0x18, Some(7 << 12 | 7));
    assert_eq!(nic.mdio(0x18, None), 0x0c00 | 0x8000 | 7);
    nic.dev.link_changed(false);
    assert_eq!(nic.mdio(1, None) & 0x04, 0);
    assert_eq!(nic.mdio(0x19, None), 0);
    // A PHY at another address answers all ones.
    nic.write(
        MAC_MI_COM,
        2 << 21 | 2 << 16 | MI_COM_CMD_READ | MI_COM_BUSY,
    );
    assert_eq!(nic.read(MAC_MI_COM) & 0xffff, 0xffff);
}

#[test]
fn a_frame_is_sent_and_the_status_block_reports_its_consumer() {
    let mut nic = Nic::new();
    nic.rings();
    let frame = tcp_frame(MAC, PEER, b"hello tigon", 0x18);
    nic.mem
        .write_slice(&frame[..20], GuestAddress(BUFFERS))
        .unwrap();
    nic.mem
        .write_slice(&frame[20..], GuestAddress(BUFFERS + 0x100))
        .unwrap();
    nic.put_tx(0, BUFFERS, 20, 0, 0);
    nic.put_tx(1, BUFFERS + 0x100, frame.len() - 20, TXD_FLAG_END, 0);
    let tag = nic.status()[1];
    nic.write(SND_PROD_MBOX_0, 2);
    assert_eq!(nic.dev.link().take_sent(), vec![frame]);
    let status = nic.status();
    assert_eq!(status[0] & SD_STATUS_UPDATED, SD_STATUS_UPDATED);
    assert_eq!(status[1], tag + 1, "a new tag");
    assert_eq!(status[4] >> 16, 2, "tx_consumer");
}

#[test]
fn checksum_vlan_and_segmentation_requests_are_done_from_the_frame() {
    let mut nic = Nic::new();
    nic.rings();
    // A checksum request: the stack left the field as it liked.
    let mut frame = tcp_frame(MAC, PEER, b"0123456789", 0x18);
    frame[24..26].copy_from_slice(&[0x55, 0x66]);
    let ip_checksum_before = frame[24..26].to_vec();
    frame[50..52].copy_from_slice(&[0xde, 0xad]);
    nic.mem.write_slice(&frame, GuestAddress(BUFFERS)).unwrap();
    nic.put_tx(
        0,
        BUFFERS,
        frame.len(),
        TXD_FLAG_END | TXD_FLAG_TCPUDP_CSUM,
        0,
    );
    nic.write(SND_PROD_MBOX_0, 1);
    let sent = nic.dev.link().take_sent();
    assert_eq!(sent.len(), 1);
    let (flags, csum) = receive_checksums(&sent[0]);
    assert_ne!(flags & RXD_FLAG_TCPUDP_CSUM, 0, "the TCP checksum verifies");
    assert_eq!(csum & 0xffff, 0xffff);
    assert_eq!(
        sent[0][24..26],
        ip_checksum_before[..],
        "the IP header is the stack's"
    );

    // A VLAN tag to insert.
    let frame = tcp_frame(MAC, PEER, b"tagged", 0x18);
    nic.mem.write_slice(&frame, GuestAddress(BUFFERS)).unwrap();
    nic.put_tx(
        1,
        BUFFERS,
        frame.len(),
        TXD_FLAG_END | TXD_FLAG_VLAN,
        0x0007,
    );
    nic.write(SND_PROD_MBOX_0, 2);
    let sent = nic.dev.link().take_sent();
    assert_eq!(sent[0][12..16], [0x81, 0x00, 0x00, 0x07]);
    assert_eq!(sent[0][16..], frame[12..]);

    // Segmentation (HW_TSO_3): the MSS in the upper half of the tag word,
    // header-length bits above it; the stack zeroed both checksums and put
    // one segment's length in the IP header.
    let payload: Vec<u8> = (0..3000u32).map(|i| i as u8).collect();
    let mut frame = tcp_frame(MAC, PEER, &payload, 0x19);
    frame[16..18].copy_from_slice(&(1000u16 + 40).to_be_bytes());
    frame[24..26].fill(0);
    frame[50..52].fill(0);
    nic.mem.write_slice(&frame, GuestAddress(BUFFERS)).unwrap();
    let mss = 1000 | (40 & 0xc) << 12;
    nic.put_tx(2, BUFFERS, frame.len(), TXD_FLAG_END, mss << 16);
    nic.write(SND_PROD_MBOX_0, 3);
    let sent = nic.dev.link().take_sent();
    assert_eq!(sent.len(), 3);
    let mut joined = Vec::new();
    for (i, segment) in sent.iter().enumerate() {
        assert_eq!(segment.len(), 54 + 1000);
        assert!(checksums_verify(segment), "segment {i} verifies");
        let total = u16::from_be_bytes([segment[16], segment[17]]);
        assert_eq!(usize::from(total), segment.len() - 14);
        assert_eq!(
            u16::from_be_bytes([segment[18], segment[19]]),
            0x1234 + i as u16
        );
        let sequence = u32::from_be_bytes(segment[38..42].try_into().unwrap());
        assert_eq!(sequence, 1000 + 1000 * i as u32);
        let flags = segment[47];
        assert_eq!(flags & 0x09 != 0, i == 2, "FIN and PSH on the last only");
        joined.extend_from_slice(&segment[54..]);
    }
    assert_eq!(joined, payload);
}

#[test]
fn a_received_frame_lands_in_a_standard_buffer_with_its_return_descriptor() {
    let mut nic = Nic::new();
    nic.rings();
    let frame = tcp_frame(PEER, MAC, b"incoming", 0x18);
    let mut good = frame.clone();
    crate::nic::tg3::l4_checksum(&mut good);
    let mut ip = good.clone();
    ipv4_header_checksum(&mut ip);
    assert!(nic.dev.receive(&ip));
    // The status block waits for the end of the batch.
    let before = nic.status();
    assert_eq!(before[4] & 0xffff, 0);
    nic.dev.poll_timers(Instant::now());
    let status = nic.status();
    assert_eq!(status[4] & 0xffff, 1, "rx_producer");
    assert_eq!(status[2] >> 16, 1, "the standard ring's consumer");
    let desc = nic.ret_desc(0);
    let length = (desc[2] & 0xffff) as usize;
    assert_eq!(length, ip.len() + 4, "the frame with its FCS");
    assert_eq!(desc[2] >> 16, 0, "the standard ring index");
    assert_eq!(desc[1], BUFFERS as u32);
    assert_eq!(desc[7], 0x1_0000, "the opaque word of the buffer");
    assert_ne!(desc[3] & RXD_FLAG_END, 0);
    assert_ne!(desc[3] & RXD_FLAG_TCPUDP_CSUM, 0);
    assert_eq!(desc[4] & 0xffff, 0xffff, "tg3_rx's CHECKSUM_UNNECESSARY");
    let mut data = vec![0u8; ip.len()];
    nic.mem
        .read_slice(&mut data, GuestAddress(BUFFERS))
        .unwrap();
    assert_eq!(data, ip);

    // Another host's frame is filtered; a bad checksum is not flagged.
    let other = tcp_frame(PEER, [2, 0, 0, 0, 0, 1], b"x", 0x18);
    assert!(nic.dev.receive(&other));
    let mut bad = ip.clone();
    *bad.last_mut().unwrap() ^= 0xff;
    assert!(nic.dev.receive(&bad));
    nic.dev.poll_timers(Instant::now());
    assert_eq!(nic.status()[4] & 0xffff, 2);
    assert_eq!(nic.ret_desc(1)[3] & RXD_FLAG_TCPUDP_CSUM, 0);

    // A tagged frame comes up stripped, its tag in the descriptor.
    let mut tagged = ip[..12].to_vec();
    tagged.extend_from_slice(&[0x81, 0x00, 0x00, 0x05]);
    tagged.extend_from_slice(&ip[12..]);
    assert!(nic.dev.receive(&tagged));
    let desc = nic.ret_desc(2);
    assert_ne!(desc[3] & RXD_FLAG_VLAN, 0);
    assert_eq!(desc[5] & 0xffff, 5);

    // With the standard ring used up, frames are held.
    for _ in 3..8 {
        assert!(nic.dev.receive(&ip));
    }
    assert!(!nic.dev.receive(&ip), "no buffer: held");
    nic.write(STD_PROD_MBOX, 9);
    assert!(nic.dev.receive(&ip), "a posted buffer takes it");
}

#[test]
fn msi_follows_the_tagged_status_protocol_in_one_shot_mode() {
    let mut nic = Nic::new();
    nic.rings();
    nic.enable_msi();
    nic.dev
        .config_write(MISC_HOST_CTRL / 4, 0, &0x0000_0200u32.to_le_bytes());
    nic.messages();
    // tg3_enable_ints: the last tag, twice, then HOSTCC_MODE's now.
    nic.write(INT_MBOX_0, 0);
    nic.write(INT_MBOX_0, 0);
    assert_eq!(nic.messages(), 0, "nothing new");
    nic.write(HOSTCC_MODE, HOSTCC_MODE_ENABLE | HOSTCC_MODE_NOW);
    let messages = std::mem::take(&mut *nic.msi.0.lock());
    assert_eq!(
        messages,
        vec![MsiMessage {
            address: MSI_ADDRESS,
            data: 7
        }]
    );
    assert!(!nic.line.0.load(Ordering::SeqCst), "no INTx with MSI");
    // One shot: more status sends nothing until the mailbox is written.
    nic.write(HOSTCC_MODE, HOSTCC_MODE_ENABLE | HOSTCC_MODE_NOW);
    assert_eq!(nic.messages(), 0);
    let tag = nic.status()[1];
    // The driver acknowledges an older tag: a new message at once.
    nic.write(INT_MBOX_0, (tag - 1) << 24);
    assert_eq!(nic.messages(), 1);
    // It acknowledges the newest: nothing due.
    nic.write(INT_MBOX_0, tag << 24);
    assert_eq!(nic.messages(), 0);
    // A masked mailbox holds the next one back until it is unmasked.
    nic.write(INT_MBOX_0, 1);
    nic.write(HOSTCC_MODE, HOSTCC_MODE_ENABLE | HOSTCC_MODE_NOW);
    assert_eq!(nic.messages(), 0);
    nic.write(INT_MBOX_0, tag << 24);
    assert_eq!(nic.messages(), 1);
}

#[test]
fn the_drivers_msi_test_sees_its_interrupt() {
    // tg3_ints_init turns the message block on once, and the chip reset
    // of tg3_init_hw that follows keeps it on: only the 5780 class puts it
    // back after a reset.
    let mut nic = Nic::new();
    nic.enable_msi();
    nic.write(MSGINT_MODE, MSGINT_MODE_ENABLE);
    nic.write(GRC_MISC_CFG, GRC_MISC_CFG_CORECLK_RESET | 1 << 29);
    assert_eq!(nic.read(MSGINT_MODE), MSGINT_MODE_ENABLE);
    nic.rings();
    // tg3_test_interrupt with one shot off: the ISR writes the mailbox.
    let mode = nic.read(MSGINT_MODE);
    nic.write(MSGINT_MODE, mode | MSGINT_MODE_ONE_SHOT_DISABLE);
    nic.dev
        .config_write(MISC_HOST_CTRL / 4, 0, &0x0000_0202u32.to_le_bytes());
    nic.write(INT_MBOX_0, 1);
    nic.messages();
    nic.dev
        .config_write(MISC_HOST_CTRL / 4, 0, &0x0000_0200u32.to_le_bytes());
    nic.write(INT_MBOX_0, 0);
    nic.write(HOSTCC_MODE, HOSTCC_MODE_ENABLE | HOSTCC_MODE_NOW);
    assert_eq!(nic.messages(), 1);
    // Without one shot a second update while due sends no second message.
    nic.write(HOSTCC_MODE, HOSTCC_MODE_ENABLE | HOSTCC_MODE_NOW);
    assert_eq!(nic.messages(), 0);
    nic.write(INT_MBOX_0, 1);
    assert_eq!(nic.read(INT_MBOX_0), 1, "what the test reads back");
}

#[test]
fn intx_is_the_level_without_msi_and_masks_with_the_host_control_bit() {
    let mut nic = Nic::new();
    nic.rings();
    nic.dev
        .config_write(MISC_HOST_CTRL / 4, 0, &0x0000_0200u32.to_le_bytes());
    nic.write(INT_MBOX_0, 0);
    nic.write(HOSTCC_MODE, HOSTCC_MODE_ENABLE | HOSTCC_MODE_NOW);
    assert!(nic.line.0.load(Ordering::SeqCst));
    let tag = nic.status()[1];
    nic.write(INT_MBOX_0, tag << 24);
    assert!(!nic.line.0.load(Ordering::SeqCst), "acknowledged");
    nic.write(HOSTCC_MODE, HOSTCC_MODE_ENABLE | HOSTCC_MODE_NOW);
    assert!(nic.line.0.load(Ordering::SeqCst));
    nic.dev
        .config_write(MISC_HOST_CTRL / 4, 0, &0x0000_0202u32.to_le_bytes());
    assert!(!nic.line.0.load(Ordering::SeqCst), "MASK_PCI_INT");
    // GRC_LOCAL_CTRL's interrupt set forces it, its clear ends it.
    nic.dev
        .config_write(MISC_HOST_CTRL / 4, 0, &0x0000_0200u32.to_le_bytes());
    nic.write(INT_MBOX_0, (tag + 1) << 24);
    assert!(!nic.line.0.load(Ordering::SeqCst));
    nic.write(GRC_LOCAL_CTRL, GRC_LCLCTRL_SETINT);
    assert!(nic.line.0.load(Ordering::SeqCst));
    nic.write(GRC_LOCAL_CTRL, GRC_LCLCTRL_CLEARINT);
    assert!(!nic.line.0.load(Ordering::SeqCst));
}

#[test]
fn a_link_change_is_reported_in_the_status_block_and_mac_status() {
    let mut nic = Nic::new();
    nic.rings();
    nic.write(MAC_STATUS, MAC_STATUS_LNKSTATE_CHANGED);
    nic.dev.link_changed(false);
    assert_ne!(nic.status()[0] & SD_STATUS_LINK_CHG, 0);
    assert_ne!(nic.read(MAC_STATUS) & MAC_STATUS_LNKSTATE_CHANGED, 0);
    // tg3_clear_mac_status: the change bit clears by writing it.
    nic.write(MAC_STATUS, MAC_STATUS_LNKSTATE_CHANGED);
    assert_eq!(nic.read(MAC_STATUS) & MAC_STATUS_LNKSTATE_CHANGED, 0);
    nic.write(HOSTCC_MODE, HOSTCC_MODE_ENABLE | HOSTCC_MODE_NOW);
    assert_eq!(nic.status()[0] & SD_STATUS_LINK_CHG, 0);
    // Without carrier a frame is lost on the wire.
    let frame = tcp_frame(MAC, PEER, b"lost", 0x18);
    nic.mem.write_slice(&frame, GuestAddress(BUFFERS)).unwrap();
    nic.put_tx(0, BUFFERS, frame.len(), TXD_FLAG_END, 0);
    nic.write(SND_PROD_MBOX_0, 1);
    assert!(nic.dev.link().take_sent().is_empty());
    assert_eq!(nic.status()[4] >> 16, 1, "but consumed");
}

/// Card #3277, stop G1705: macOS leaves the checksum of the IPv4 header to
/// the chip (`TXD_FLAG_IP_CSUM`), also of a frame that is no TCP or UDP. A
/// frame without the flag and an IPv6 frame go out as they are.
#[test]
fn the_ip_header_checksum_is_filled_when_the_descriptor_asks_for_it() {
    let mut nic = Nic::new();
    nic.rings();
    let tcp = tcp_frame(MAC, PEER, b"to the peer", 0x18);
    let mut icmp = tcp.clone();
    icmp[14 + 9] = 1;
    let mut v6 = tcp.clone();
    v6[12..14].copy_from_slice(&[0x86, 0xdd]);
    let both = TXD_FLAG_IP_CSUM | TXD_FLAG_TCPUDP_CSUM;
    let cases = [
        (&tcp, both),
        (&icmp, TXD_FLAG_IP_CSUM),
        (&icmp, 0),
        (&v6, TXD_FLAG_IP_CSUM),
    ];
    for (i, (frame, flags)) in cases.iter().enumerate() {
        let at = BUFFERS + 0x800 * i as u64;
        nic.mem.write_slice(frame, GuestAddress(at)).unwrap();
        nic.put_tx(i as u64, at, frame.len(), TXD_FLAG_END | flags, 0);
    }
    nic.write(SND_PROD_MBOX_0, cases.len() as u32);
    let sent = nic.dev.link().take_sent();
    assert_eq!(sent.len(), cases.len());
    assert!(checksums_verify(&sent[0]));
    assert_eq!(fold(ones_sum(0, &sent[1][14..34])), 0xffff);
    assert_eq!(sent[1][34..], icmp[34..], "nothing but the header");
    assert_eq!((&sent[2], &sent[3]), (&icmp, &v6));
}

/// Card #3277, stop G1704: the driver of macOS restarts the negotiation of
/// the PHY and waits for the link event that ends it, and polls nothing.
/// The event also comes after a restore that falls between the two.
#[test]
fn a_restarted_negotiation_ends_in_a_link_event() {
    let mut nic = Nic::new();
    nic.rings();
    nic.write(MAC_STATUS, MAC_STATUS_LNKSTATE_CHANGED);
    let tag = nic.status()[1];
    nic.mdio(0, Some(0x1340));
    assert_eq!(nic.status()[1], tag, "not inside the write");
    let now = Instant::now();
    assert!(nic.dev.poll_timers(now).is_some_and(|at| at > now));
    let saved = nic.dev.save_state().unwrap();
    assert_eq!(nic.dev.poll_timers(now + NEGOTIATION), None);
    assert_eq!(nic.status()[1], tag + 1);
    assert_ne!(nic.status()[0] & SD_STATUS_LINK_CHG, 0);
    assert_ne!(nic.read(MAC_STATUS) & MAC_STATUS_LNKSTATE_CHANGED, 0);
    let mut other = Nic::new();
    other.dev.restore_state(&saved).unwrap();
    assert_eq!(other.dev.poll_timers(Instant::now()), None);
    assert_ne!(other.read(MAC_STATUS) & MAC_STATUS_LNKSTATE_CHANGED, 0);
    // Without a cable nothing answers the negotiation.
    nic.dev.link_changed(false);
    nic.mdio(0, Some(0x1340));
    assert_eq!(nic.dev.poll_timers(Instant::now()), None);
}

/// Card #3815, stop G3460: the link is down from a reset of the PHY or a
/// restart of its negotiation until the link event. The driver of macOS sets
/// up a link that is up with a pause of 1 s and then looks for another
/// change, so no event may come in that time.
#[test]
fn the_link_is_down_until_the_event_that_ends_a_negotiation() {
    for control in [0x8000, 0x1200] {
        let mut nic = Nic::new();
        nic.rings();
        let up = BMSR_LINK | BMSR_AN_COMPLETE;
        assert_eq!(nic.mdio(1, None) & up, up);
        nic.write(MAC_STATUS, MAC_STATUS_LNKSTATE_CHANGED);
        let before = Instant::now();
        nic.mdio(0, Some(control));
        assert_eq!(nic.mdio(1, None) & up, 0, "down after {control:#x}");
        assert_eq!(nic.mdio(MII_TG3_AUX_STAT as u32, None), 0);
        // The pause of the driver passes with no event.
        let pause = before + std::time::Duration::from_secs(1);
        assert!(nic.dev.poll_timers(pause).is_some_and(|at| at > pause));
        assert_eq!(nic.read(MAC_STATUS) & MAC_STATUS_LNKSTATE_CHANGED, 0);
        assert_eq!(nic.mdio(1, None) & up, 0);
        // The end is one event, and the link is up with it.
        assert_eq!(nic.dev.poll_timers(Instant::now() + NEGOTIATION), None);
        assert_ne!(nic.read(MAC_STATUS) & MAC_STATUS_LNKSTATE_CHANGED, 0);
        assert_eq!(nic.mdio(1, None) & up, up);
        // A PHY that is powered down ends its negotiation without one.
        nic.write(MAC_STATUS, MAC_STATUS_LNKSTATE_CHANGED);
        nic.mdio(0, Some(control));
        nic.mdio(0, Some(0x0800));
        assert_eq!(nic.dev.poll_timers(Instant::now() + NEGOTIATION), None);
        assert_eq!(nic.read(MAC_STATUS) & MAC_STATUS_LNKSTATE_CHANGED, 0);
    }
}

#[test]
fn the_state_survives_a_snapshot_and_a_reset_returns_power_on() {
    let mut nic = Nic::new();
    nic.rings();
    let frame = tcp_frame(PEER, MAC, b"snap", 0x18);
    assert!(nic.dev.receive(&frame));
    nic.dev.poll_timers(Instant::now());
    let saved = nic.dev.save_state().unwrap();
    let mut other = Nic::new();
    other.dev.restore_state(&saved).unwrap();
    assert_eq!(other.read_mem(SRAM_SEND_RCB as u32 + 4), TX_RING as u32);
    assert_eq!(other.read(RCVDBDI_STD_BD + 4), STD_RING as u32);
    assert_eq!(other.dev.ret_prod, 1);
    assert_eq!(other.dev.status_tag, nic.dev.status_tag);
    assert!(other.dev.restore_state(b"{}").is_err());
    nic.dev.reset().unwrap();
    assert_eq!(nic.read(RCVDBDI_STD_BD + 4), 0);
    assert_eq!(nic.dev.config_read(1) & 0xffff, 0, "decoding off");
    assert_eq!(nic.read_mem(SRAM_SEND_RCB as u32 + 4), 0);
}
