//! The GENET model driven the way the BSD and Linux drivers drive it (RS5,
//! RS7): the identity and the MDIO bus at probe, the rings and the status
//! blocks of an open interface, the interrupts, the filters, and a snapshot.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use vm_memory::{Bytes, GuestAddress};

use super::*;

const MAC: [u8; 6] = [0xdc, 0xa6, 0x32, 0x00, 0x00, 0x01];
const RX_BUFFERS: u64 = 0x1_0000;
const TX_BUFFERS: u64 = 0x8_0000;
const RX_BUF_LEN: u32 = 2048;
/// The default rings as Linux lays them out: receive ring 16 over all 256
/// descriptors, transmit ring 16 over the 128 after the four priority rings.
const TX_START: u32 = 128;
const TX_COUNT: u32 = 128;

#[derive(Default)]
struct Line(AtomicBool);

impl IrqLine for Line {
    fn set_level(&self, high: bool) {
        self.0.store(high, Ordering::SeqCst);
    }
}

struct Nic {
    dev: Genet,
    mem: GuestMemory,
    lines: [Arc<Line>; 2],
}

fn ring(engine: usize, ring: usize, register: usize) -> usize {
    engine + RINGS + RING_SIZE * ring + register
}

impl Nic {
    fn new() -> Self {
        let mem = GuestMemory::from_ranges(&[(GuestAddress(0), 1 << 20)]).unwrap();
        let lines = [Arc::new(Line::default()), Arc::new(Line::default())];
        let dev = Genet::new(
            "genet",
            MAC,
            mem.clone(),
            [lines[0].clone(), lines[1].clone()],
        )
        .unwrap();
        Self { dev, mem, lines }
    }

    fn read(&mut self, offset: usize) -> u32 {
        let mut data = [0; 4];
        self.dev.read(offset as u64, &mut data);
        u32::from_le_bytes(data)
    }

    fn write(&mut self, offset: usize, value: u32) {
        self.dev.write(offset as u64, &value.to_le_bytes());
    }

    fn mdio(&mut self, read: bool, address: u32, reg: u32, value: u16) -> u32 {
        let op = if read { MDIO_READ } else { MDIO_WRITE };
        let command = op | (address << 21) | (reg << 16) | u32::from(value);
        // unimac-mdio writes the command, then sets the start bit.
        self.write(UMAC_MDIO_CMD, command);
        let command = self.read(UMAC_MDIO_CMD);
        self.write(UMAC_MDIO_CMD, command | MDIO_START_BUSY);
        self.read(UMAC_MDIO_CMD)
    }

    /// What an open interface has set up: the status blocks, the 2-byte
    /// alignment, both default rings with their buffers, both engines, the
    /// MAC enabled out of reset, and the done interrupts unmasked.
    fn open(&mut self) {
        self.dev.link_changed(true);
        self.write(TBUF_CTRL, TBUF_64B_EN);
        self.write(RBUF_CTRL, RBUF_64B_EN | RBUF_ALIGN_2B);
        let rx = |r| ring(RDMA, DEFAULT_RING, r);
        self.write(rx(RING_BUF_SIZE), (256 << 16) | RX_BUF_LEN);
        self.write(rx(RING_START_ADDR), 0);
        self.write(rx(RING_END_ADDR), 256 * 3 - 1);
        self.write(rx(RING_ENGINE_PTR), 0);
        self.write(rx(RDMA_PROD_INDEX), 0);
        self.write(rx(RDMA_CONS_INDEX), 0);
        for index in 0..256u64 {
            let at = RDMA + 12 * index as usize;
            self.write(at + 4, (RX_BUFFERS + index * u64::from(RX_BUF_LEN)) as u32);
            self.write(at + 8, 0);
        }
        let tx = |r| ring(TDMA, DEFAULT_RING, r);
        self.write(tx(RING_BUF_SIZE), (TX_COUNT << 16) | RX_BUF_LEN);
        self.write(tx(RING_START_ADDR), TX_START * 3);
        self.write(tx(RING_END_ADDR), (TX_START + TX_COUNT) * 3 - 1);
        self.write(tx(RING_ENGINE_PTR), TX_START * 3);
        self.write(tx(TDMA_PROD_INDEX), 0);
        self.write(tx(TDMA_CONS_INDEX), 0);
        let enable = DMA_EN | 1 << (DEFAULT_RING + 1);
        self.write(RDMA + DMA_CTRL, enable);
        self.write(TDMA + DMA_CTRL, enable);
        self.write(UMAC_CMD, CMD_TX_EN | CMD_RX_EN | (2 << 2));
        self.write(
            INTRL2_0 + CPU_MASK_CLEAR,
            IRQ_RXDMA_DONE | IRQ_TXDMA_DONE | IRQ_MDIO_DONE,
        );
    }

    /// Queue `fragments` as one frame on transmit ring 16 from descriptor
    /// `first` of the ring, and write the producer index.
    fn transmit(&mut self, first: u32, fragments: &[&[u8]], csum: bool) {
        let mut address = TX_BUFFERS + u64::from(first % 64) * 0x1000;
        for (index, fragment) in fragments.iter().enumerate() {
            self.mem
                .write_slice(fragment, GuestAddress(address))
                .unwrap();
            let mut status = (fragment.len() as u32) << 16 | 0x3f << 7 | 1 << 6;
            if index == 0 {
                status |= DESC_SOP;
                if csum {
                    status |= DESC_TX_DO_CSUM;
                }
            }
            if index == fragments.len() - 1 {
                status |= DESC_EOP;
            }
            let descriptor = (TX_START + (first + index as u32) % TX_COUNT) as usize;
            let at = TDMA + 12 * descriptor;
            self.write(at, status);
            self.write(at + 4, address as u32);
            self.write(at + 8, (address >> 32) as u32);
            address += fragment.len() as u64;
        }
        let producer = self.read(ring(TDMA, DEFAULT_RING, TDMA_PROD_INDEX));
        self.write(
            ring(TDMA, DEFAULT_RING, TDMA_PROD_INDEX),
            (producer + fragments.len() as u32) & 0xffff,
        );
    }

    /// The received frame at consumer index `index`: its status word and
    /// its buffer from the status block on.
    fn received(&mut self, index: u32) -> (u32, Vec<u8>) {
        let status = self.read(RDMA + 12 * (index as usize % 256));
        let length = ((status >> 16) & 0xfff) as usize;
        let mut data = vec![0; length];
        self.mem
            .read_slice(
                &mut data,
                GuestAddress(RX_BUFFERS + u64::from(index % 256) * u64::from(RX_BUF_LEN)),
            )
            .unwrap();
        (status, data)
    }
}

/// A frame to the station of `MAC`, from the switch.
fn frame_to(destination: [u8; 6], length: usize) -> Vec<u8> {
    let mut frame = vec![0u8; length];
    frame[..6].copy_from_slice(&destination);
    frame[6..12].copy_from_slice(&[2, 0, 0, 0, 0, 1]);
    frame[12..14].copy_from_slice(&0x0800u16.to_be_bytes());
    for (index, byte) in frame[14..].iter_mut().enumerate() {
        *byte = (index * 7 + 3) as u8;
    }
    frame
}

/// A transmit status block whose checksum word is `info`.
fn tsb(info: u32) -> Vec<u8> {
    let mut block = vec![0u8; STATUS_BLOCK];
    block[TSB_CSUM_INFO..TSB_CSUM_INFO + 4].copy_from_slice(&info.to_le_bytes());
    block
}

#[test]
fn the_identity_is_genet_5_0_and_the_mac_registers_hold_the_station() {
    let mut nic = Nic::new();
    // bcmgenet: the major field 6 is version 5; EPHY 0.
    assert_eq!(nic.read(SYS_REV_CTRL), 0x0600_0000);
    nic.write(SYS_REV_CTRL, 0);
    assert_eq!(nic.read(SYS_REV_CTRL), 0x0600_0000);
    assert_eq!(nic.read(UMAC_MAC0), 0xdca6_3200);
    assert_eq!(nic.read(UMAC_MAC1), 0x0001);
    // Both interrupt controllers start with every source masked.
    assert_eq!(nic.read(INTRL2_0 + CPU_MASK_STATUS), u32::MAX);
    assert_eq!(nic.read(INTRL2_1 + CPU_MASK_STATUS), u32::MAX);
    // Both engines report themselves and every ring off until enabled:
    // Linux waits for the engine's bit and the bits of rings 0 to 4.
    assert_eq!(nic.read(RDMA + DMA_STATUS), 0x3_ffff);
    nic.write(TDMA + DMA_CTRL, DMA_EN | 1 << 1 | 1 << 17);
    assert_eq!(
        nic.read(TDMA + DMA_STATUS),
        0x3_ffff & !(1 | 1 << 1 | 1 << 17)
    );
    nic.write(TDMA + DMA_CTRL, 1 << 1);
    assert_eq!(nic.read(TDMA + DMA_STATUS) & 0x3f, 0x3f);
    // Registers that no rule names keep what is written.
    nic.write(0x08c, 0x0001_0040);
    assert_eq!(nic.read(0x08c), 0x0001_0040);
    nic.write(0x8000 + 4 * 100, 0x1234_5678);
    assert_eq!(nic.read(0x8000 + 4 * 100), 0x1234_5678);
}

#[test]
fn the_phy_answers_on_mdio_address_1_and_its_link_follows_the_switch() {
    let mut nic = Nic::new();
    nic.write(INTRL2_0 + CPU_MASK_CLEAR, IRQ_MDIO_DONE);
    let id1 = nic.mdio(true, 1, 2, 0);
    assert_eq!(id1 & MDIO_START_BUSY, 0, "the command is done at once");
    assert_eq!(id1 & MDIO_READ_FAIL, 0);
    assert_eq!(id1 & 0xffff, u32::from(PHY_ID[0]));
    assert_eq!(nic.mdio(true, 1, 3, 0) & 0xffff, u32::from(PHY_ID[1]));
    // MDIO_DONE is raised on the line of INTRL2_0.
    assert_ne!(nic.read(INTRL2_0 + CPU_STAT) & IRQ_MDIO_DONE, 0);
    assert!(nic.lines[0].0.load(Ordering::SeqCst));
    nic.write(INTRL2_0 + CPU_CLEAR, IRQ_MDIO_DONE);
    assert!(!nic.lines[0].0.load(Ordering::SeqCst));
    // No PHY at another address.
    assert_ne!(nic.mdio(true, 2, 2, 0) & MDIO_READ_FAIL, 0);

    // No switch: no link. Then link up, negotiated at 1000 full.
    let bmsr = nic.mdio(true, 1, 1, 0) & 0xffff;
    assert_eq!(bmsr as u16 & (BMSR_LINK | BMSR_AN_COMPLETE), 0);
    nic.dev.link_changed(true);
    let bmsr = nic.mdio(true, 1, 1, 0) & 0xffff;
    assert_eq!(bmsr as u16, 0x796d);
    assert_eq!(nic.mdio(true, 1, 10, 0) & 0xffff, 0x3c00);
    // A restart of the negotiation completes at once; a reset restores
    // the advertisement; a power-down drops the link.
    nic.mdio(false, 1, 4, 0x0061);
    assert_eq!(nic.mdio(true, 1, 4, 0) & 0xffff, 0x0061);
    nic.mdio(false, 1, 0, 0x1340);
    assert_eq!(nic.mdio(true, 1, 0, 0) & 0xffff, 0x1140);
    nic.mdio(false, 1, 0, 0x9140);
    assert_eq!(nic.mdio(true, 1, 4, 0) & 0xffff, 0x01e1);
    nic.mdio(false, 1, 0, 0x1940);
    assert_eq!(nic.mdio(true, 1, 1, 0) as u16 & BMSR_LINK, 0);
}

#[test]
fn a_frame_in_fragments_leaves_without_its_status_block_and_with_its_checksum() {
    let mut nic = Nic::new();
    nic.open();
    // An IPv4 UDP frame whose checksum field holds the pseudo-header's
    // partial sum, as Linux leaves it for CHECKSUM_PARTIAL.
    let mut frame = [0u8; 14 + 20 + 8 + 30];
    frame[..6].copy_from_slice(&[2, 0, 0, 0, 0, 1]);
    frame[6..12].copy_from_slice(&MAC);
    frame[12..14].copy_from_slice(&0x0800u16.to_be_bytes());
    let ip = 14;
    frame[ip] = 0x45;
    frame[ip + 2..ip + 4].copy_from_slice(&50u16.to_be_bytes());
    frame[ip + 8] = 64;
    frame[ip + 9] = 17;
    frame[ip + 12..ip + 16].copy_from_slice(&[10, 42, 0, 50]);
    frame[ip + 16..ip + 20].copy_from_slice(&[10, 42, 0, 1]);
    let udp = ip + 20;
    frame[udp..udp + 2].copy_from_slice(&5000u16.to_be_bytes());
    frame[udp + 2..udp + 4].copy_from_slice(&9u16.to_be_bytes());
    frame[udp + 4..udp + 6].copy_from_slice(&38u16.to_be_bytes());
    for (index, byte) in frame[udp + 8..].iter_mut().enumerate() {
        *byte = index as u8;
    }
    let pseudo = ones_sum(ones_sum(0, &frame[ip + 12..ip + 20]), &[0, 17, 0, 38]);
    frame[udp + 6..udp + 8].copy_from_slice(&fold(pseudo).to_be_bytes());
    let info = TX_CSUM_LV | (udp as u32) << 16 | (udp + 6) as u32 | TX_CSUM_PROTO_UDP;
    let block = tsb(info);
    nic.transmit(0, &[&block, &frame[..20], &frame[20..]], true);

    let sent = nic.dev.link().take_sent();
    assert_eq!(sent.len(), 1);
    let wire = &sent[0];
    assert_eq!(wire.len(), frame.len(), "the status block is not sent");
    assert_eq!(wire[..udp + 6], frame[..udp + 6]);
    assert_eq!(wire[udp + 8..], frame[udp + 8..]);
    // The UDP checksum verifies over the pseudo-header.
    let check = fold(ones_sum(
        ones_sum(ones_sum(0, &wire[ip + 12..ip + 20]), &[0, 17, 0, 38]),
        &wire[udp..],
    ));
    assert_eq!(check, 0xffff);
    // Three descriptors done: the consumer moved by three, the engine's
    // pointer by nine words, and TXDMA_DONE is up on INTRL2_0.
    assert_eq!(nic.read(ring(TDMA, DEFAULT_RING, TDMA_CONS_INDEX)), 3);
    assert_eq!(
        nic.read(ring(TDMA, DEFAULT_RING, RING_ENGINE_PTR)),
        (TX_START + 3) * 3
    );
    assert_ne!(nic.read(INTRL2_0 + CPU_STAT) & IRQ_TXDMA_DONE, 0);
    assert!(nic.lines[0].0.load(Ordering::SeqCst));
}

#[test]
fn a_frame_without_the_checksum_request_is_sent_as_it_is() {
    let mut nic = Nic::new();
    nic.open();
    let frame = frame_to([2, 0, 0, 0, 0, 1], 100);
    let block = tsb(TX_CSUM_LV | 34 << 16 | 40);
    nic.transmit(0, &[&block, &frame], false);
    assert_eq!(nic.dev.link().take_sent(), vec![frame]);
}

#[test]
fn the_transmit_ring_wraps_at_its_end_and_a_priority_ring_raises_intrl2_1() {
    let mut nic = Nic::new();
    nic.open();
    // 130 frames through the 128 descriptors of ring 16.
    for index in 0..130u32 {
        let frame = frame_to([2, 0, 0, 0, 0, 1], 60 + index as usize);
        nic.transmit(2 * index, &[&tsb(0), &frame], false);
    }
    let sent = nic.dev.link().take_sent();
    assert_eq!(sent.len(), 130);
    assert_eq!(sent[129].len(), 189);
    assert_eq!(nic.read(ring(TDMA, DEFAULT_RING, TDMA_CONS_INDEX)), 260);
    assert_eq!(
        nic.read(ring(TDMA, DEFAULT_RING, RING_ENGINE_PTR)),
        (TX_START + 260 % TX_COUNT) * 3
    );

    // Ring 1 over descriptors 32 to 63, enabled beside ring 16.
    let base = |r| ring(TDMA, 1, r);
    nic.write(base(RING_START_ADDR), 32 * 3);
    nic.write(base(RING_END_ADDR), 64 * 3 - 1);
    nic.write(base(RING_ENGINE_PTR), 32 * 3);
    nic.write(INTRL2_1 + CPU_MASK_CLEAR, 0xffff_ffff);
    let ctrl = nic.read(TDMA + DMA_CTRL);
    nic.write(TDMA + DMA_CTRL, ctrl | 1 << 2);
    let frame = frame_to([2, 0, 0, 0, 0, 1], 80);
    nic.mem
        .write_slice(&frame, GuestAddress(TX_BUFFERS))
        .unwrap();
    let at = TDMA + 12 * 32;
    nic.write(at, (frame.len() as u32) << 16 | DESC_SOP | DESC_EOP);
    nic.write(at + 4, TX_BUFFERS as u32);
    nic.write(TBUF_CTRL, 0);
    nic.write(base(TDMA_PROD_INDEX), 1);
    assert_eq!(nic.dev.link().take_sent(), vec![frame]);
    assert_eq!(nic.read(INTRL2_1 + CPU_STAT), 1 << 1);
    assert!(nic.lines[1].0.load(Ordering::SeqCst));
}

#[test]
fn nothing_leaves_while_the_mac_is_in_reset_or_the_engine_is_off() {
    let mut nic = Nic::new();
    nic.open();
    nic.write(UMAC_CMD, CMD_SW_RESET);
    nic.transmit(0, &[&tsb(0), &frame_to([2, 0, 0, 0, 0, 1], 60)], false);
    assert!(nic.dev.link().take_sent().is_empty());
    assert_eq!(nic.read(ring(TDMA, DEFAULT_RING, TDMA_CONS_INDEX)), 2);
    // With the engine off the descriptors wait for it.
    nic.write(UMAC_CMD, CMD_TX_EN | CMD_RX_EN);
    nic.write(TDMA + DMA_CTRL, 1 << (DEFAULT_RING + 1));
    nic.transmit(2, &[&tsb(0), &frame_to([2, 0, 0, 0, 0, 1], 61)], false);
    assert!(nic.dev.link().take_sent().is_empty());
    assert_eq!(nic.read(ring(TDMA, DEFAULT_RING, TDMA_CONS_INDEX)), 2);
    nic.write(TDMA + DMA_CTRL, DMA_EN | 1 << (DEFAULT_RING + 1));
    assert_eq!(nic.dev.link().take_sent().len(), 1);
    assert_eq!(nic.read(ring(TDMA, DEFAULT_RING, TDMA_CONS_INDEX)), 4);
}

#[test]
fn a_received_frame_follows_its_status_block_and_two_bytes_of_alignment() {
    let mut nic = Nic::new();
    nic.open();
    let frame = frame_to(MAC, 100);
    assert!(nic.dev.receive(&frame));
    assert_eq!(nic.read(ring(RDMA, DEFAULT_RING, RDMA_PROD_INDEX)), 1);
    let (status, data) = nic.received(0);
    assert_eq!(status >> 16, 64 + 2 + 100);
    assert_eq!(status & (DESC_SOP | DESC_EOP), DESC_SOP | DESC_EOP);
    assert_eq!(status & (DESC_RX_BROADCAST | DESC_RX_MULTICAST), 0);
    // The status block repeats the status word; its checksum word is 0.
    assert_eq!(u32::from_le_bytes(data[..4].try_into().unwrap()), status);
    assert_eq!(data[8..12], [0; 4]);
    assert_eq!(data[66..], frame[..]);
    assert_ne!(nic.read(INTRL2_0 + CPU_STAT) & IRQ_RXDMA_DONE, 0);
    assert!(nic.lines[0].0.load(Ordering::SeqCst));

    // A short frame is padded to the shortest on the wire, and a broadcast
    // is marked so.
    assert!(nic.dev.receive(&frame_to([0xff; 6], 42)));
    let (status, _) = nic.received(1);
    assert_eq!(status >> 16, 66 + 60);
    assert_ne!(status & DESC_RX_BROADCAST, 0);
    // With the CRC forwarded the frame check sequence follows the frame.
    let cmd = nic.read(UMAC_CMD);
    nic.write(UMAC_CMD, cmd | CMD_CRC_FWD);
    assert!(nic.dev.receive(&frame));
    let (status, data) = nic.received(2);
    assert_eq!(status >> 16, 66 + 104);
    assert_eq!(data[166..], super::super::fcs(&frame));
}

#[test]
fn a_full_receive_ring_holds_the_frame_until_the_consumer_frees_a_buffer() {
    let mut nic = Nic::new();
    nic.open();
    for _ in 0..256 {
        assert!(nic.dev.receive(&frame_to(MAC, 64)));
    }
    assert!(!nic.dev.receive(&frame_to(MAC, 64)), "the ring is full");
    nic.write(ring(RDMA, DEFAULT_RING, RDMA_CONS_INDEX), 1);
    assert!(nic.dev.receive(&frame_to(MAC, 70)));
    assert_eq!(nic.read(ring(RDMA, DEFAULT_RING, RDMA_PROD_INDEX)), 257);
    // The engine's pointer wrapped: frame 256 is in descriptor 0 again.
    let (status, _) = nic.received(256);
    assert_eq!(status >> 16, 66 + 70);
    // The 16-bit index wraps through 0xffff.
    let mut nic = Nic::new();
    nic.open();
    nic.write(ring(RDMA, DEFAULT_RING, RDMA_PROD_INDEX), 0xffff);
    nic.write(ring(RDMA, DEFAULT_RING, RDMA_CONS_INDEX), 0xffff);
    assert!(nic.dev.receive(&frame_to(MAC, 64)));
    assert_eq!(nic.read(ring(RDMA, DEFAULT_RING, RDMA_PROD_INDEX)), 0);
}

#[test]
fn the_filters_take_the_match_entries_or_the_station_and_promiscuous_takes_all() {
    let mut nic = Nic::new();
    nic.open();
    let other = [2, 0, 0, 0, 0, 9];
    // No entry enabled: the station, broadcast and multicast.
    assert!(nic.dev.receive(&frame_to(other, 64)));
    assert!(nic.dev.receive(&frame_to(MAC, 64)));
    assert!(nic.dev.receive(&frame_to([0x33, 0x33, 0, 0, 0, 1], 64)));
    assert_eq!(nic.read(ring(RDMA, DEFAULT_RING, RDMA_PROD_INDEX)), 2);
    // Linux: broadcast in entry 0, the station in entry 1, enabled from
    // bit 16 down.
    nic.write(UMAC_MDF_ADDR, 0xffff);
    nic.write(UMAC_MDF_ADDR + 4, 0xffff_ffff);
    nic.write(UMAC_MDF_ADDR + 8, 0xdca6);
    nic.write(UMAC_MDF_ADDR + 12, 0x3200_0001);
    nic.write(UMAC_MDF_CTRL, 0x1_8000);
    assert!(nic.dev.receive(&frame_to([0x33, 0x33, 0, 0, 0, 1], 64)));
    assert!(nic.dev.receive(&frame_to([0xff; 6], 64)));
    assert!(nic.dev.receive(&frame_to(MAC, 64)));
    assert_eq!(nic.read(ring(RDMA, DEFAULT_RING, RDMA_PROD_INDEX)), 4);
    let cmd = nic.read(UMAC_CMD);
    nic.write(UMAC_CMD, cmd | CMD_PROMISC);
    assert!(nic.dev.receive(&frame_to(other, 64)));
    assert_eq!(nic.read(ring(RDMA, DEFAULT_RING, RDMA_PROD_INDEX)), 5);
    // With the receiver off a frame is consumed and dropped.
    nic.write(UMAC_CMD, CMD_TX_EN);
    assert!(nic.dev.receive(&frame_to(MAC, 64)));
    assert_eq!(nic.read(ring(RDMA, DEFAULT_RING, RDMA_PROD_INDEX)), 5);
}

#[test]
fn a_frame_too_long_for_the_buffer_is_dropped_and_counted() {
    let mut nic = Nic::new();
    nic.open();
    nic.write(ring(RDMA, DEFAULT_RING, RING_BUF_SIZE), (256 << 16) | 256);
    assert!(nic.dev.receive(&frame_to(MAC, 300)));
    let producer = nic.read(ring(RDMA, DEFAULT_RING, RDMA_PROD_INDEX));
    assert_eq!(producer, 1 << 16, "no buffer used, one discard counted");
}

#[test]
fn a_snapshot_keeps_the_rings_and_a_reset_clears_them() {
    let mut nic = Nic::new();
    nic.open();
    assert!(nic.dev.receive(&frame_to(MAC, 64)));
    nic.transmit(0, &[&tsb(0), &frame_to([2, 0, 0, 0, 0, 1], 60)], false);
    let state = nic.dev.save_state().unwrap();

    let mut other = Nic::new();
    other.dev.restore_state(&state).unwrap();
    other.dev.link_changed(true);
    assert_eq!(other.read(ring(RDMA, DEFAULT_RING, RDMA_PROD_INDEX)), 1);
    assert_eq!(other.read(ring(TDMA, DEFAULT_RING, TDMA_CONS_INDEX)), 2);
    assert!(other.lines[0].0.load(Ordering::SeqCst));
    // The restored device receives where the saved one stopped.
    assert!(other.dev.receive(&frame_to(MAC, 64)));
    assert_eq!(other.read(ring(RDMA, DEFAULT_RING, RDMA_PROD_INDEX)), 2);
    assert!(other.dev.restore_state(b"{}").is_err());

    // While quiesced, frames wait.
    nic.dev.quiesce();
    assert!(!nic.dev.receive(&frame_to(MAC, 64)));
    nic.dev.resume_snapshot();
    assert!(nic.dev.receive(&frame_to(MAC, 64)));

    nic.dev.reset().unwrap();
    assert_eq!(nic.read(ring(RDMA, DEFAULT_RING, RDMA_PROD_INDEX)), 0);
    assert_eq!(nic.read(UMAC_CMD), 0);
    assert_eq!(nic.read(UMAC_MAC0), 0xdca6_3200);
    assert!(!nic.lines[0].0.load(Ordering::SeqCst));
}

#[test]
fn without_ring_16_the_lowest_enabled_ring_receives_and_raises_intrl2_1() {
    // Linux 6.12: receive ring 0 alone, over all 256 descriptors.
    let mut nic = Nic::new();
    nic.open();
    let rx = |r| ring(RDMA, 0, r);
    nic.write(rx(RING_BUF_SIZE), (256 << 16) | RX_BUF_LEN);
    nic.write(rx(RING_START_ADDR), 0);
    nic.write(rx(RING_END_ADDR), 256 * 3 - 1);
    nic.write(rx(RING_ENGINE_PTR), 0);
    nic.write(RDMA + DMA_CTRL, DMA_EN | 1 << 1);
    nic.write(INTRL2_1 + CPU_MASK_CLEAR, 1 << 16);
    assert!(nic.dev.receive(&frame_to(MAC, 100)));
    assert_eq!(nic.read(rx(RDMA_PROD_INDEX)), 1);
    assert_eq!(nic.read(ring(RDMA, DEFAULT_RING, RDMA_PROD_INDEX)), 0);
    assert_eq!(nic.read(INTRL2_1 + CPU_STAT), 1 << 16);
    assert!(nic.lines[1].0.load(Ordering::SeqCst));
    let (status, data) = nic.received(0);
    assert_eq!(status >> 16, 166);
    assert_eq!(data[66..], frame_to(MAC, 100)[..]);
    // With the engine off nothing is received.
    nic.write(RDMA + DMA_CTRL, 1 << 1);
    assert!(nic.dev.receive(&frame_to(MAC, 100)));
    assert_eq!(nic.read(rx(RDMA_PROD_INDEX)), 1);
}

/// The CM4's tree has its PHY at MDIO address 0 (card RC7).
#[test]
fn the_phy_answers_at_the_address_of_the_boards_tree() {
    let mut nic = Nic::new();
    nic.dev.set_phy_address(0);
    let id = nic.mdio(true, 0, 2, 0);
    assert_eq!(id & MDIO_READ_FAIL, 0);
    assert_eq!(id & 0xffff, 0x766d);
    assert_ne!(nic.mdio(true, 1, 2, 0) & MDIO_READ_FAIL, 0);
}
