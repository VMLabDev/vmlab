//! The Ethernet function of the SMSC (Microchip) LAN9514 (`0424:ec00`) on
//! port 1 of its hub, the NIC of the Pi 3B (phase raspi RD3, card RC12),
//! as Linux's `smsc95xx` drives it.
//!
//! - Vendor request 0xa1 reads a 32-bit register of the function and 0xa0
//!   writes one (the register in wIndex, four bytes of data); 0xa2 reads
//!   the statistics, which are 0.
//! - Bulk OUT endpoint 2 takes a frame behind TX command words A (the
//!   buffer's length, its first and last segment bits and a data offset)
//!   and B (the frame's length, and the checksum request, which puts a
//!   word in front of the frame: where the sum starts in its low half and
//!   where it goes in its high half).
//! - Bulk IN endpoint 1 gives frames behind a status word (the length with
//!   the frame check sequence in bits 29:16) and the receive offset of
//!   HW_CFG, each followed by the four bytes of the FCS and, when the
//!   receive checksum is on, by two bytes of the sum past its Ethernet
//!   header, and padded to four bytes but the last; more than one in a transfer when HW_CFG asks.
//! - Interrupt IN endpoint 3 has nothing to report: the guest's PHY driver
//!   polls.
//! - The EEPROM holds the MAC at offset 1 (behind the signature 0xa5), and
//!   the internal PHY answers on MDIO address 1 through MII_ADDR and
//!   MII_DATA.
//!
//! Sources: the LAN9514 data sheet of Microchip (RS4) and Linux's
//! `smsc95xx` (RS5), both *from memory*; no file was opened. The guest's
//! boot in the S1 test of `hv/crates/vmlab-hv-tests/tests/s1_raspi.rs`
//! settled what memory did not.

use super::{
    Connection, PHY_ADDRESS, Phy, Standard, device_descriptor, insert_l4_checksum, receive_sum,
};
use crate::nic::{fold, ones_sum};
use crate::usb::{
    SetupPacket, UsbDevice, UsbSpeed, UsbTransfer,
    state::{Reader, Writer, invalid},
};
use crate::{DeviceError, Snapshot};

const ID_REV: u32 = 0x00;
const INT_STS: u32 = 0x08;
const RX_CFG: u32 = 0x0c;
const TX_CFG: u32 = 0x10;
const HW_CFG: u32 = 0x14;
const PM_CTRL: u32 = 0x20;
const E2P_CMD: u32 = 0x30;
const E2P_DATA: u32 = 0x34;
const MAC_CR: u32 = 0x100;
const ADDRH: u32 = 0x104;
const ADDRL: u32 = 0x108;
const MII_ADDR: u32 = 0x114;
const MII_DATA: u32 = 0x118;
const COE_CR: u32 = 0x130;

/// The chip ID of the LAN9512 and LAN9514, and revision 2.
const CHIP: u32 = 0xec00_0002;

const HW_CFG_SRST: u32 = 1 << 0;
const HW_CFG_LRST: u32 = 1 << 3;
const HW_CFG_MEF: u32 = 1 << 5;
const PM_CTL_PHY_RST: u32 = 1 << 4;
const PM_CTL_DEV_RDY: u32 = 1 << 7;
const E2P_CMD_BUSY: u32 = 1 << 31;
const E2P_CMD_LOADED: u32 = 1 << 9;
const MAC_CR_RXEN: u32 = 1 << 2;
const MAC_CR_TXEN: u32 = 1 << 3;
const MAC_CR_BCAST_OFF: u32 = 1 << 11;
const MAC_CR_PRMS: u32 = 1 << 18;
const MII_BUSY: u32 = 1 << 0;
const MII_WRITE: u32 = 1 << 1;
const TX_CMD_A_LAST_SEG: u32 = 1 << 12;
const TX_CMD_A_FIRST_SEG: u32 = 1 << 13;
const TX_CMD_B_CSUM: u32 = 1 << 14;
const RX_COE: u32 = 1 << 0;

/// The function and its register file.
pub struct Smsc95xx {
    standard: Standard,
    regs: Vec<u32>,
    mac: [u8; 6],
    eeprom: [u8; 512],
    phy: Phy,
    connection: Connection,
    /// A frame whose segments came in more than one buffer.
    partial: Vec<u8>,
}

impl Smsc95xx {
    pub fn new(mac: [u8; 6], connection: Connection) -> Self {
        let mut eeprom = [0xffu8; 512];
        eeprom[0] = 0xa5;
        eeprom[1..7].copy_from_slice(&mac);
        let mut device = Self {
            standard: Standard::default(),
            regs: vec![0; 0x140 / 4],
            mac,
            eeprom,
            phy: Phy::new(false),
            connection,
            partial: Vec::new(),
        };
        device.reset_registers();
        device
    }

    /// The connection, for tests.
    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    /// The registers after a reset: what the EEPROM loads, the MAC among it.
    fn reset_registers(&mut self) {
        self.regs.fill(0);
        let [a, b, c, d, e, f] = self.mac;
        self.regs[(ADDRL / 4) as usize] = u32::from_le_bytes([a, b, c, d]);
        self.regs[(ADDRH / 4) as usize] = u32::from_le_bytes([e, f, 0, 0]);
        self.phy.reset();
        self.partial.clear();
    }

    fn reg(&self, register: u32) -> u32 {
        self.regs.get((register / 4) as usize).copied().unwrap_or(0)
    }

    fn read_register(&self, register: u32) -> u32 {
        match register {
            ID_REV => CHIP,
            PM_CTRL => self.reg(PM_CTRL) | PM_CTL_DEV_RDY,
            E2P_CMD => self.reg(E2P_CMD) | E2P_CMD_LOADED,
            _ => self.reg(register),
        }
    }

    fn write_register(&mut self, register: u32, value: u32) {
        let Some(slot) = self.regs.get_mut((register / 4) as usize) else {
            return;
        };
        match register {
            ID_REV => {}
            INT_STS => *slot &= !value,
            // The flushes are done at once.
            RX_CFG => *slot = value & !1,
            TX_CFG => *slot = value & !1,
            HW_CFG => {
                if value & (HW_CFG_LRST | HW_CFG_SRST) != 0 {
                    let kept = value & !(HW_CFG_LRST | HW_CFG_SRST);
                    self.reset_registers();
                    self.regs[(HW_CFG / 4) as usize] = kept;
                } else {
                    *slot = value;
                }
            }
            PM_CTRL => {
                if value & PM_CTL_PHY_RST != 0 {
                    self.phy.reset();
                }
                *slot = value & !(PM_CTL_PHY_RST | PM_CTL_DEV_RDY);
            }
            E2P_CMD => {
                *slot = value & !E2P_CMD_BUSY;
                // Read (command 0): the byte at the address. The write
                // commands change nothing, as the EEPROM is not written.
                if value & E2P_CMD_BUSY != 0 && (value >> 28) & 7 == 0 {
                    let byte = self.eeprom[(value & 0x1ff) as usize];
                    self.regs[(E2P_DATA / 4) as usize] = u32::from(byte);
                }
            }
            MII_ADDR => {
                *slot = value & !MII_BUSY;
                if value & MII_BUSY != 0 && (value >> 11) & 0x1f == PHY_ADDRESS {
                    let register = (value >> 6) & 0x1f;
                    if value & MII_WRITE != 0 {
                        self.phy.write(register, self.reg(MII_DATA) as u16);
                    } else {
                        let up = self.connection.up();
                        self.regs[(MII_DATA / 4) as usize] = u32::from(self.phy.read(register, up));
                    }
                } else if value & MII_BUSY != 0 && value & MII_WRITE == 0 {
                    self.regs[(MII_DATA / 4) as usize] = 0xffff;
                }
            }
            _ => *slot = value,
        }
    }

    /// The bytes of one bulk OUT transfer: each frame behind its two
    /// command words.
    fn send(&mut self, mut data: &[u8]) {
        while data.len() >= 8 {
            let a = u32::from_le_bytes(data[0..4].try_into().unwrap());
            let b = u32::from_le_bytes(data[4..8].try_into().unwrap());
            let offset = ((a >> 16) & 0x1f) as usize;
            let size = (a & 0x7ff) as usize;
            let Some(buffer) = data.get(8 + offset..8 + offset + size) else {
                return;
            };
            if a & TX_CMD_A_FIRST_SEG != 0 {
                self.partial.clear();
            }
            self.partial.extend_from_slice(buffer);
            data = &data[(8 + offset + size).next_multiple_of(4).min(data.len())..];
            if a & TX_CMD_A_LAST_SEG == 0 {
                continue;
            }
            let length = (b & 0x7ff) as usize;
            let mut frame = std::mem::take(&mut self.partial);
            frame.truncate(length);
            if b & TX_CMD_B_CSUM != 0 {
                if frame.len() < 4 {
                    continue;
                }
                let preamble = u32::from_le_bytes(frame[0..4].try_into().unwrap());
                frame.drain(..4);
                insert_checksum(&mut frame, preamble);
            }
            if self.reg(MAC_CR) & MAC_CR_TXEN != 0 && frame.len() >= 14 {
                self.connection.send(frame);
            }
        }
    }

    fn accepts(&self, destination: &[u8]) -> bool {
        let mac_cr = self.reg(MAC_CR);
        if mac_cr & MAC_CR_PRMS != 0 {
            return true;
        }
        if destination == [0xff; 6] {
            return mac_cr & MAC_CR_BCAST_OFF == 0;
        }
        // Multicast passes: the hash filter is not modelled.
        destination[0] & 1 != 0 || destination == self.station()
    }

    fn station(&self) -> [u8; 6] {
        let low = self.reg(ADDRL).to_le_bytes();
        let high = self.reg(ADDRH).to_le_bytes();
        [low[0], low[1], low[2], low[3], high[0], high[1]]
    }

    /// The received frames that fit in `max_length`, each behind its
    /// status word.
    fn receive(&mut self, max_length: usize) -> UsbTransfer {
        if self.reg(MAC_CR) & MAC_CR_RXEN == 0 {
            return UsbTransfer::Nak;
        }
        let several = self.reg(HW_CFG) & HW_CFG_MEF != 0;
        let offset = ((self.reg(HW_CFG) >> 9) & 3) as usize;
        let coe = self.reg(COE_CR) & RX_COE != 0;
        let mut out = Vec::new();
        let mut frames = 0;
        // The frames that this function's filter drops are taken off the
        // wire too.
        let mut accepted = Vec::new();
        self.connection.receive(|frame| {
            if frame.len() < 14 {
                return true;
            }
            let mut frame = frame.to_vec();
            if frame.len() < 60 {
                frame.resize(60, 0);
            }
            let size = frame.len() + 4 + if coe { 2 } else { 0 };
            let needed = (4 + offset + size).next_multiple_of(4);
            if frames > 0 && (!several || out.len() + needed > max_length) {
                return false;
            }
            accepted.push(frame);
            frames += 1;
            out.resize(out.len() + needed, 0);
            true
        });
        out.clear();
        let mut end = 0;
        for frame in accepted {
            if !self.accepts(&frame[0..6]) {
                continue;
            }
            let size = frame.len() + 4 + if coe { 2 } else { 0 };
            out.extend(((size as u32) << 16).to_le_bytes());
            out.resize(out.len() + offset, 0);
            out.extend_from_slice(&frame);
            out.extend(crate::nic::fcs(&frame));
            // The sum follows the FCS: the driver takes the last two bytes
            // of the frame, then the four before them.
            if coe {
                out.extend(receive_sum(&frame).to_be_bytes());
            }
            end = out.len();
            out.resize(out.len().next_multiple_of(4), 0);
        }
        // The transfer ends with the last frame: no padding after it. The
        // driver hands the rest of the transfer on as a frame of its own
        // when the last one does not end it, and counts a length error.
        out.truncate(end);
        if out.is_empty() {
            return UsbTransfer::Nak;
        }
        out.truncate(max_length);
        UsbTransfer::Ack(out)
    }
}

/// The checksum that the preamble asks for: the ones' complement sum from
/// its start (low half) to the end of the frame, complemented and stored
/// where its high half says. The guest put the sum of the pseudo-header in
/// that place.
fn insert_checksum(frame: &mut [u8], preamble: u32) {
    let start = (preamble & 0xffff) as usize;
    let at = (preamble >> 16) as usize;
    if start >= frame.len() || at + 2 > frame.len() {
        // Not a request that this frame can satisfy: compute it whole.
        insert_l4_checksum(frame);
        return;
    }
    let mut checksum = !fold(ones_sum(0, &frame[start..]));
    // UDP sends 0 as 0xffff.
    if checksum == 0 && at == start + 6 {
        checksum = 0xffff;
    }
    frame[at..at + 2].copy_from_slice(&checksum.to_be_bytes());
}

impl UsbDevice for Smsc95xx {
    fn speed(&self) -> UsbSpeed {
        UsbSpeed::High
    }

    fn reset(&mut self) {
        self.standard.reset();
        self.reset_registers();
    }

    fn control(&mut self, s: SetupPacket, data: &[u8]) -> UsbTransfer {
        let device = device_descriptor(0x0424, 0xec00, 0x0200);
        if let Some(answer) = self.standard.answer(
            s,
            &device,
            ["Standard Microsystems Corp.", "LAN9514", "000000000001"],
        ) {
            return answer;
        }
        match (s.request_type, s.request) {
            (0xc0, 0xa1) => UsbTransfer::Ack(
                self.read_register(u32::from(s.index))
                    .to_le_bytes()
                    .to_vec(),
            ),
            (0x40, 0xa0) if data.len() == 4 => {
                self.write_register(
                    u32::from(s.index),
                    u32::from_le_bytes(data.try_into().unwrap()),
                );
                UsbTransfer::Ack(Vec::new())
            }
            (0xc0, 0xa2) => UsbTransfer::Ack(vec![0; s.length as usize]),
            _ => UsbTransfer::Stall,
        }
    }

    fn transfer(&mut self, endpoint: u8, data: &[u8], max_length: usize) -> UsbTransfer {
        let index = usize::from(endpoint & 0x0f);
        if self.standard.halted.get(index).copied().unwrap_or(true) || index == 0 {
            return UsbTransfer::Stall;
        }
        if self.standard.configuration == 0 {
            return UsbTransfer::Nak;
        }
        match endpoint {
            0x81 => self.receive(max_length),
            0x02 => {
                self.send(data);
                UsbTransfer::Ack(Vec::new())
            }
            0x83 => UsbTransfer::Nak,
            _ => UsbTransfer::Stall,
        }
    }
}

/// The function in a snapshot (RG7, card RC13): its device state, its
/// register file, the EEPROM, the PHY and a frame whose segments are not
/// all in. Frames received from the switch and not yet handed to the guest
/// are not kept: a restore loses them, as a cable pulled for a moment would.
impl Snapshot for Smsc95xx {
    fn state_id(&self) -> String {
        "usb-smsc95xx".into()
    }
    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        let mut w = Writer(b"VHVSMS01".to_vec());
        self.standard.save(&mut w);
        super::save_words(&mut w, &self.regs);
        w.bytes(&self.eeprom);
        self.phy.save(&mut w);
        w.bytes(&self.partial);
        Ok(w.0)
    }
    fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceError> {
        let mut r = Reader(bytes);
        if r.take(8)? != b"VHVSMS01" {
            return Err(invalid());
        }
        let standard = Standard::restore(&mut r)?;
        let mut regs = vec![0; self.regs.len()];
        super::restore_words(&mut r, &mut regs)?;
        let eeprom: [u8; 512] = r.bytes(512)?.try_into().map_err(|_| invalid())?;
        self.phy.restore(&mut r)?;
        let partial = r.bytes(1 << 16)?.to_vec();
        r.end()?;
        self.standard = standard;
        self.regs = regs;
        self.eeprom = eeprom;
        self.partial = partial;
        Ok(())
    }
}
