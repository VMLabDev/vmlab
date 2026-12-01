use super::lan78xx::Lan78xx;
use super::smsc95xx::Smsc95xx;
use super::*;
use crate::usb::UsbDevice;

const MAC: [u8; 6] = [0xb8, 0x27, 0xeb, 0x7a, 0x6b, 0x01];

fn setup(request_type: u8, request: u8, value: u16, index: u16, length: u16) -> SetupPacket {
    SetupPacket {
        request_type,
        request,
        value,
        index,
        length,
    }
}

fn read(device: &mut dyn UsbDevice, register: u16) -> u32 {
    match device.control(setup(0xc0, 0xa1, 0, register, 4), &[]) {
        UsbTransfer::Ack(bytes) => u32::from_le_bytes(bytes.try_into().unwrap()),
        other => panic!("{other:?}"),
    }
}

fn write(device: &mut dyn UsbDevice, register: u16, value: u32) {
    assert_eq!(
        device.control(setup(0x40, 0xa0, 0, register, 4), &value.to_le_bytes()),
        UsbTransfer::Ack(vec![])
    );
}

fn configure(device: &mut dyn UsbDevice) {
    assert_eq!(
        device.control(setup(0, 9, 1, 0, 0), &[]),
        UsbTransfer::Ack(vec![])
    );
}

/// An IPv4 UDP frame to `destination` with `payload`, its checksums
/// filled in when `checksums`.
fn udp_frame(destination: [u8; 6], payload: &[u8]) -> Vec<u8> {
    let mut frame = destination.to_vec();
    frame.extend([2, 0, 0, 0, 0, 1, 0x08, 0x00]);
    let total = (20 + 8 + payload.len()) as u16;
    frame.extend([
        0x45,
        0,
        (total >> 8) as u8,
        total as u8,
        0,
        1,
        0,
        0,
        64,
        17,
        0,
        0,
    ]);
    frame.extend([10, 42, 0, 1, 10, 42, 0, 50]);
    let udp = (8 + payload.len()) as u16;
    frame.extend([0x30, 0x39, 0x00, 0x35, (udp >> 8) as u8, udp as u8, 0, 0]);
    frame.extend_from_slice(payload);
    frame
}

fn l4_checksum_ok(frame: &[u8]) -> bool {
    let (_, protocol, l4, pseudo) = l4_of(frame).unwrap();
    let length = (frame.len() - l4) as u32;
    fold(ones_sum(
        pseudo + u32::from(protocol) + length,
        &frame[l4..],
    )) == 0xffff
}

#[test]
fn the_smsc95xx_identifies_itself_and_its_phy_and_reads_its_eeprom() {
    let mut nic = Smsc95xx::new(MAC, Connection::new(None).unwrap());
    configure(&mut nic);
    assert_eq!(read(&mut nic, 0x00) >> 16, 0xec00);
    // A lite reset is done at once; the MAC stays.
    write(&mut nic, 0x14, 1 << 3);
    assert_eq!(read(&mut nic, 0x14) & (1 << 3), 0);
    assert_eq!(
        read(&mut nic, 0x108),
        u32::from_le_bytes([0xb8, 0x27, 0xeb, 0x7a])
    );
    // The PHY's identifier through MII_ADDR: address 1, register 2.
    write(&mut nic, 0x114, (1 << 11) | (2 << 6) | 1);
    assert_eq!(read(&mut nic, 0x114) & 1, 0);
    assert_eq!(read(&mut nic, 0x118), 0x766d);
    // No switch: no link.
    write(&mut nic, 0x114, (1 << 11) | (1 << 6) | 1);
    assert_eq!(read(&mut nic, 0x118) & 4, 0);
    // A PHY at another address answers all ones.
    write(&mut nic, 0x114, (3 << 11) | (2 << 6) | 1);
    assert_eq!(read(&mut nic, 0x118), 0xffff);
    // The EEPROM: the MAC at offset 1.
    for (offset, byte) in MAC.iter().enumerate() {
        write(&mut nic, 0x30, (1 << 31) | (offset as u32 + 1));
        assert_eq!(read(&mut nic, 0x30) & (1 << 31), 0);
        assert_eq!(read(&mut nic, 0x34), u32::from(*byte));
    }
}

#[test]
fn the_smsc95xx_sends_a_frame_with_its_checksum_inserted() {
    let mut nic = Smsc95xx::new(MAC, Connection::new(None).unwrap());
    configure(&mut nic);
    write(&mut nic, 0x100, (1 << 3) | (1 << 2));
    let mut frame = udp_frame([0xff; 6], &[1, 2, 3, 4, 5]);
    // The guest's partial checksum: the sum of the pseudo-header.
    let (_, _, l4, pseudo) = l4_of(&frame).unwrap();
    let seed = fold(pseudo + 17 + (frame.len() - l4) as u32);
    frame[l4 + 6..l4 + 8].copy_from_slice(&seed.to_be_bytes());
    let preamble = ((l4 as u32 + 6) << 16) | l4 as u32;
    let mut urb = Vec::new();
    let length = (frame.len() + 4) as u32;
    urb.extend((length | (1 << 12) | (1 << 13)).to_le_bytes());
    urb.extend((length | (1 << 14)).to_le_bytes());
    urb.extend(preamble.to_le_bytes());
    urb.extend_from_slice(&frame);
    assert_eq!(nic.transfer(0x02, &urb, 0), UsbTransfer::Ack(vec![]));
    let sent = nic.connection().take_sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].len(), frame.len());
    assert!(l4_checksum_ok(&sent[0]));
}

#[test]
fn the_smsc95xx_gives_received_frames_behind_status_words_with_their_sums() {
    let mut nic = Smsc95xx::new(MAC, Connection::new(None).unwrap());
    configure(&mut nic);
    assert_eq!(nic.transfer(0x81, &[], 16384), UsbTransfer::Nak);
    // Receive on, several frames per transfer, the receive checksum on.
    write(&mut nic, 0x100, 1 << 2);
    write(&mut nic, 0x14, 1 << 5);
    write(&mut nic, 0x130, 1);
    let one = udp_frame(MAC, &[9; 100]);
    let two = udp_frame([0xff; 6], &[7; 3]);
    let other = udp_frame([2, 0, 0, 0, 0, 9], &[1]);
    for frame in [&one, &other, &two] {
        nic.connection().inject(frame);
    }
    let UsbTransfer::Ack(urb) = nic.transfer(0x81, &[], 16384) else {
        panic!()
    };
    let size = (u32::from_le_bytes(urb[0..4].try_into().unwrap()) >> 16) as usize;
    assert_eq!(size, one.len() + 2 + 4);
    assert_eq!(&urb[4..4 + one.len()], &one[..]);
    let sum = u16::from_be_bytes([urb[8 + one.len()], urb[9 + one.len()]]);
    assert_eq!(sum, receive_sum(&one));
    let next = (4 + size).next_multiple_of(4);
    let size2 = (u32::from_le_bytes(urb[next..next + 4].try_into().unwrap()) >> 16) as usize;
    // The short broadcast is padded to 60 bytes.
    assert_eq!(size2, 60 + 2 + 4);
    // The last frame ends the transfer: no padding after it.
    assert_eq!(urb.len(), next + 4 + size2);
    assert_eq!(nic.transfer(0x81, &[], 16384), UsbTransfer::Nak);
    assert_eq!(nic.transfer(0x83, &[], 16), UsbTransfer::Nak);
}

#[test]
fn the_lan7800_resets_reports_its_blocks_and_moves_frames() {
    let mut nic = Lan78xx::new(MAC, Connection::new(None).unwrap());
    configure(&mut nic);
    assert_eq!(read(&mut nic, 0x000) >> 16, 0x7800);
    write(&mut nic, 0x010, 1 << 1);
    assert_eq!(read(&mut nic, 0x010) & 2, 0);
    write(&mut nic, 0x014, 1 << 4);
    assert_eq!(read(&mut nic, 0x014) & 0x90, 0x80);
    assert_eq!(
        read(&mut nic, 0x11c),
        u32::from_le_bytes([0xb8, 0x27, 0xeb, 0x7a])
    );
    // A gigabit PHY.
    write(&mut nic, 0x120, (1 << 11) | (15 << 6) | 1);
    assert_eq!(read(&mut nic, 0x124), 0x3000);
    // Disabled blocks say so; enabled ones do not.
    assert_eq!(read(&mut nic, 0x108) & 2, 2);
    write(&mut nic, 0x108, 1);
    write(&mut nic, 0x0c4, 1 << 31);
    assert_eq!(read(&mut nic, 0x108) & 2, 0);
    assert_eq!(read(&mut nic, 0x0c4) & (1 << 15), 0);
    write(&mut nic, 0x104, 1);
    write(&mut nic, 0x0c0, 1 << 31);
    write(&mut nic, 0x0b0, (1 << 10) | (1 << 1));
    // Two frames in one transfer, the second with its checksums asked for.
    let one = udp_frame([0xff; 6], &[1; 20]);
    let mut two = udp_frame([0xff; 6], &[2; 33]);
    two[14 + 10] = 0x12;
    let mut urb = Vec::new();
    urb.extend((one.len() as u32 | (1 << 22)).to_le_bytes());
    urb.extend(0u32.to_le_bytes());
    urb.extend_from_slice(&one);
    urb.resize(urb.len().next_multiple_of(4), 0);
    urb.extend((two.len() as u32 | (1 << 22) | (1 << 25) | (1 << 26)).to_le_bytes());
    urb.extend(0u32.to_le_bytes());
    urb.extend_from_slice(&two);
    assert_eq!(nic.transfer(0x02, &urb, 0), UsbTransfer::Ack(vec![]));
    let sent = nic.connection().take_sent();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0], one);
    assert!(l4_checksum_ok(&sent[1]));
    assert_eq!(fold(ones_sum(0, &sent[1][14..34])), 0xffff);
    // A received frame behind its three command words.
    let frame = udp_frame(MAC, &[5; 80]);
    nic.connection().inject(&frame);
    let UsbTransfer::Ack(urb) = nic.transfer(0x81, &[], 16384) else {
        panic!()
    };
    let a = u32::from_le_bytes(urb[0..4].try_into().unwrap());
    assert_eq!(a & 0x3fff, frame.len() as u32 + 4);
    assert_ne!(a & (1 << 14), 0);
    assert_eq!(&urb[10..10 + frame.len()], &frame[..]);
}

#[test]
fn large_send_cuts_a_tcp_frame_at_the_mss() {
    let mut frame = vec![0xff; 6];
    frame.extend([2, 0, 0, 0, 0, 1, 0x08, 0x00]);
    let payload = 3000usize;
    let total = (20 + 20 + payload) as u16;
    frame.extend([
        0x45,
        0,
        (total >> 8) as u8,
        total as u8,
        0x12,
        0x34,
        0x40,
        0,
        64,
        6,
        0,
        0,
    ]);
    frame.extend([10, 42, 0, 50, 10, 42, 0, 1]);
    frame.extend([
        0x30, 0x39, 0x23, 0x28, 0, 0, 0x10, 0, 0, 0, 0, 0, 0x50, 0x19, 0xff, 0xff,
    ]);
    frame.extend([0, 0, 0, 0]);
    frame.extend((0..payload).map(|i| i as u8));
    let pieces = segment(&frame, 1448);
    assert_eq!(pieces.len(), 3);
    let mut payloads = Vec::new();
    for (index, piece) in pieces.iter().enumerate() {
        assert!(l4_checksum_ok(piece));
        assert_eq!(fold(ones_sum(0, &piece[14..34])), 0xffff);
        let total = u16::from_be_bytes([piece[16], piece[17]]) as usize;
        assert_eq!(total, piece.len() - 14);
        let seq = u32::from_be_bytes(piece[38..42].try_into().unwrap());
        assert_eq!(seq, 0x1000 + (index * 1448) as u32);
        // FIN and PSH on the last only.
        assert_eq!(piece[47] & 0x09, if index == 2 { 0x09 } else { 0 });
        payloads.extend_from_slice(&piece[54..]);
    }
    assert_eq!(payloads, frame[54..]);
}

/// How the guest walks one bulk IN transfer with a receive offset of 2
/// (FreeBSD's `if_smsc`, RS5, and what Linux's `smsc95xx` showed in S1):
/// the frames it takes, or `None` where it counts an error.
fn smsc95xx_frames(mut urb: &[u8]) -> Option<Vec<Vec<u8>>> {
    let mut frames = Vec::new();
    if urb.len() < 14 {
        return None;
    }
    while !urb.is_empty() {
        let header = u32::from_le_bytes(urb.get(0..4)?.try_into().unwrap());
        urb = urb.get(6..)?;
        let size = ((header >> 16) & 0x3fff) as usize;
        let align = (4 - ((size + 2) % 4)) % 4;
        if size > urb.len() || size > 1514 + 12 {
            return None;
        }
        frames.push(urb[..size - 6].to_vec());
        urb = &urb[size..];
        if !urb.is_empty() {
            // Padding after the last frame is a frame of its own to the
            // driver, which it counts as a length error.
            if urb.len() <= align {
                return None;
            }
            urb = urb.get(align..)?;
        }
    }
    Some(frames)
}

#[test]
fn the_smsc95xx_packs_frames_that_the_driver_walks_without_an_error() {
    let mut nic = Smsc95xx::new(MAC, Connection::new(None).unwrap());
    configure(&mut nic);
    write(&mut nic, 0x100, 1 << 2);
    // Several frames per transfer, a receive offset of 2, the checksum.
    write(&mut nic, 0x14, (1 << 5) | (2 << 9));
    write(&mut nic, 0x130, 1);
    let sizes: Vec<usize> = (0..200)
        .map(|i| [1514, 60, 1000, 1513, 97, 1514][i % 6])
        .collect();
    let mut sent = Vec::new();
    for (i, size) in sizes.iter().enumerate() {
        let frame = udp_frame(MAC, &vec![i as u8; size - 42]);
        nic.connection().inject(&frame);
        sent.push(frame);
    }
    let mut received = Vec::new();
    while let UsbTransfer::Ack(urb) = nic.transfer(0x81, &[], 18944) {
        assert!(urb.len() <= 18944);
        received.extend(smsc95xx_frames(&urb).expect("the driver takes the transfer"));
    }
    assert_eq!(received.len(), sent.len());
    for (got, frame) in received.iter().zip(&sent) {
        assert_eq!(&got[..frame.len()], &frame[..]);
    }
}

#[test]
fn large_send_leaves_a_frame_whose_tcp_header_is_short_whole() {
    // An IPv4 TCP frame with a data offset of 0 and 13 bytes of TCP header,
    // cut at an MSS of 1: it goes whole, as it came, and nothing panics.
    let mut frame = vec![0xff; 6];
    frame.extend([2, 0, 0, 0, 0, 1, 0x08, 0x00]);
    frame.extend([0x45, 0, 0, 33, 0, 1, 0, 0, 64, 6, 0, 0]);
    frame.extend([10, 42, 0, 50, 10, 42, 0, 1]);
    frame.extend([0x30, 0x39, 0x23, 0x28, 0, 0, 0x10, 0, 0, 0, 0, 0, 0x00]);
    assert_eq!(frame.len(), 47);
    for offset in 0..5u8 {
        frame[46] = offset << 4;
        let pieces = segment(&frame, 1);
        assert_eq!(pieces.len(), 1);
        assert_eq!(pieces[0].len(), frame.len());
    }
    // The same through the LAN7800's bulk OUT endpoint with large send.
    let mut nic = Lan78xx::new(MAC, Connection::new(None).unwrap());
    configure(&mut nic);
    write(&mut nic, 0x108, 1);
    write(&mut nic, 0x0c4, 1 << 31);
    let mut urb = Vec::new();
    urb.extend((frame.len() as u32 | (1 << 22) | (1 << 27)).to_le_bytes());
    urb.extend((1u32 << 16).to_le_bytes());
    urb.extend_from_slice(&frame);
    assert_eq!(nic.transfer(0x02, &urb, 0), UsbTransfer::Ack(vec![]));
    assert_eq!(nic.connection().take_sent().len(), 1);
}

#[test]
fn an_ipv4_header_shorter_than_20_bytes_is_left_as_it_is() {
    // Frames that end inside or just past a header of 0 to 16 bytes: no
    // checksum is inserted, and nothing panics.
    for ihl in 0..5u8 {
        for len in 15..40 {
            let mut frame = vec![0xff; 6];
            frame.extend([2, 0, 0, 0, 0, 1, 0x08, 0x00]);
            frame.push(0x40 | ihl);
            frame.resize(len, 0x11);
            frame[14 + 9.min(len - 15)] = 6;
            let before = frame.clone();
            insert_ipv4_checksum(&mut frame);
            insert_l4_checksum(&mut frame);
            assert_eq!(frame, before, "ihl {ihl}, {len} bytes");
            assert_eq!(segment(&frame, 1), vec![before.clone()]);
        }
    }
    // The same through the LAN7800's bulk OUT endpoint with the IP and
    // TCP/UDP checksum insertion and large send.
    let mut nic = Lan78xx::new(MAC, Connection::new(None).unwrap());
    configure(&mut nic);
    write(&mut nic, 0x108, 1);
    write(&mut nic, 0x0c4, 1 << 31);
    for ihl in 0..5u8 {
        for (len, lso) in [(15usize, false), (18, false), (15, true), (34, true)] {
            let mut frame = vec![0xff; 6];
            frame.extend([2, 0, 0, 0, 0, 1, 0x08, 0x00]);
            frame.push(0x40 | ihl);
            frame.resize(len, 0x22);
            let mut a = frame.len() as u32 | (1 << 22) | (1 << 25) | (1 << 26);
            if lso {
                a |= 1 << 27;
            }
            let mut urb = Vec::new();
            urb.extend(a.to_le_bytes());
            urb.extend((1u32 << 16).to_le_bytes());
            urb.extend_from_slice(&frame);
            assert_eq!(nic.transfer(0x02, &urb, 0), UsbTransfer::Ack(vec![]));
            assert_eq!(nic.connection().take_sent(), vec![frame]);
        }
    }
}

/// Card Z14: on an xHCI core the functions take SET_ADDRESS, which the
/// controller sends with Address Device; an address past 127 stalls.
#[test]
fn both_functions_take_set_address() {
    let devices: [Box<dyn UsbDevice>; 2] = [
        Box::new(Smsc95xx::new(MAC, Connection::new(None).unwrap())),
        Box::new(Lan78xx::new(MAC, Connection::new(None).unwrap())),
    ];
    for mut device in devices {
        assert_eq!(
            device.control(setup(0, 5, 3, 0, 0), &[]),
            UsbTransfer::Ack(vec![])
        );
        assert_eq!(
            device.control(setup(0, 5, 128, 0, 0), &[]),
            UsbTransfer::Stall
        );
    }
}
