//! The Microchip LAN7800 (`0424:7800`), the Gigabit NIC of the Pi 3B+
//! behind the two hubs of its LAN7515 (phase raspi RD3, card RC12), as
//! Linux's `lan78xx` drives it.
//!
//! - Vendor request 0xa1 reads a 32-bit register and 0xa0 writes one (the
//!   register in wIndex), as on the LAN9514; 0xa2 reads the statistics,
//!   which are 0.
//! - Bulk OUT endpoint 2 takes frames, each behind TX command words A (the
//!   length in bits 19:0, the IP and TCP/UDP checksum insertion bits and
//!   large send) and B (the MSS of large send in bits 29:16), each padded
//!   to four bytes.
//! - Bulk IN endpoint 1 gives frames behind RX command words A (the length
//!   with the frame check sequence in bits 13:0, and the bit that tells the
//!   guest to check the checksums itself), B (the sum in its high half) and
//!   C (16 bits), each padded so that the next starts on four bytes.
//! - The block enables of the MAC and of the FIFO controller report their
//!   disabled state, the FIFO resets end at once, the data port is always
//!   ready, and the lite reset and the PHY reset are done at once. The MAC
//!   is in RX_ADDRL and RX_ADDRH from the reset, as the chip loads it from
//!   its EEPROM; the EEPROM reads blank (0xff) and the OTP 0.
//! - The internal Gigabit PHY answers on MDIO address 1 through MII_ACC and
//!   MII_DATA.
//!
//! Sources: the LAN7800 data sheet of Microchip (RS4) and Linux's
//! `lan78xx` (RS5), both *from memory*; no file was opened. The S1 test of
//! `hv/crates/vmlab-hv-tests/tests/s1_raspi.rs` with the 3B+ network
//! settled what memory did not.

use super::{
    Connection, PHY_ADDRESS, Phy, Standard, device_descriptor, insert_ipv4_checksum,
    insert_l4_checksum, receive_sum, segment,
};
use crate::usb::{
    SetupPacket, UsbDevice, UsbSpeed, UsbTransfer,
    state::{Reader, Writer, invalid},
};
use crate::{DeviceError, Snapshot};

const ID_REV: u32 = 0x000;
const INT_STS: u32 = 0x00c;
const HW_CFG: u32 = 0x010;
const PMT_CTL: u32 = 0x014;
const DP_SEL: u32 = 0x024;
const E2P_CMD: u32 = 0x040;
const E2P_DATA: u32 = 0x044;
const RFE_CTL: u32 = 0x0b0;
const FCT_RX_CTL: u32 = 0x0c0;
const FCT_TX_CTL: u32 = 0x0c4;
const MAC_CR: u32 = 0x100;
const MAC_RX: u32 = 0x104;
const MAC_TX: u32 = 0x108;
const RX_ADDRH: u32 = 0x118;
const RX_ADDRL: u32 = 0x11c;
const MII_ACC: u32 = 0x120;
const MII_DATA: u32 = 0x124;
const OTP_PWR_DN: u32 = 0x1000;
const OTP_STATUS: u32 = 0x1030;

/// Chip 0x7800, revision 2.
const CHIP: u32 = 0x7800_0002;

const HW_CFG_SRST: u32 = 1 << 0;
const HW_CFG_LRST: u32 = 1 << 1;
const PMT_CTL_PHY_RST: u32 = 1 << 4;
const PMT_CTL_READY: u32 = 1 << 7;
const DP_SEL_DPRDY: u32 = 1 << 31;
const E2P_CMD_BUSY: u32 = 1 << 31;
const MAC_CR_RST: u32 = 1 << 0;
const ENABLE: u32 = 1 << 0;
/// MAC_RX and MAC_TX: the block is disabled.
const MAC_DISABLED: u32 = 1 << 1;
const FCT_EN: u32 = 1 << 31;
const FCT_RST: u32 = 1 << 30;
/// FCT_RX_CTL's disabled and empty bits, FCT_TX_CTL's.
const FCT_RX_DIS: u32 = 1 << 20;
const FCT_RX_EMPTY: u32 = 1 << 21;
const FCT_TX_DIS: u32 = 1 << 15;
const FCT_TX_EMPTY: u32 = 1 << 16;
const RFE_BCAST_EN: u32 = 1 << 10;
const RFE_MCAST_EN: u32 = 1 << 9;
const RFE_UCAST_EN: u32 = 1 << 8;
const MII_BUSY: u32 = 1 << 0;
const MII_WRITE: u32 = 1 << 1;
const TX_CMD_A_LEN: u32 = 0x000f_ffff;
const TX_CMD_A_TPE: u32 = 1 << 25;
const TX_CMD_A_IPE: u32 = 1 << 26;
const TX_CMD_A_LSO: u32 = 1 << 27;
/// RX command A: the guest checks the checksums itself.
const RX_CMD_A_ICSM: u32 = 1 << 14;

pub struct Lan78xx {
    standard: Standard,
    regs: Vec<u32>,
    mac: [u8; 6],
    phy: Phy,
    connection: Connection,
}

impl Lan78xx {
    pub fn new(mac: [u8; 6], connection: Connection) -> Self {
        let mut device = Self {
            standard: Standard::default(),
            regs: vec![0; 0x140 / 4],
            mac,
            phy: Phy::new(true),
            connection,
        };
        device.reset_registers();
        device
    }

    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    fn reset_registers(&mut self) {
        self.regs.fill(0);
        let [a, b, c, d, e, f] = self.mac;
        self.regs[(RX_ADDRL / 4) as usize] = u32::from_le_bytes([a, b, c, d]);
        self.regs[(RX_ADDRH / 4) as usize] = u32::from_le_bytes([e, f, 0, 0]);
        self.phy.reset();
    }

    fn reg(&self, register: u32) -> u32 {
        self.regs.get((register / 4) as usize).copied().unwrap_or(0)
    }

    fn read_register(&self, register: u32) -> u32 {
        let value = self.reg(register);
        match register {
            ID_REV => CHIP,
            PMT_CTL => value | PMT_CTL_READY,
            DP_SEL => value | DP_SEL_DPRDY,
            MAC_RX | MAC_TX if value & ENABLE == 0 => value | MAC_DISABLED,
            FCT_RX_CTL => value | FCT_RX_EMPTY | if value & FCT_EN == 0 { FCT_RX_DIS } else { 0 },
            FCT_TX_CTL => value | FCT_TX_EMPTY | if value & FCT_EN == 0 { FCT_TX_DIS } else { 0 },
            // The OTP is powered and idle.
            OTP_PWR_DN | OTP_STATUS => 0,
            _ => value,
        }
    }

    fn write_register(&mut self, register: u32, value: u32) {
        let Some(slot) = self.regs.get_mut((register / 4) as usize) else {
            return;
        };
        match register {
            ID_REV => {}
            INT_STS => *slot &= !value,
            HW_CFG => {
                if value & (HW_CFG_LRST | HW_CFG_SRST) != 0 {
                    let kept = value & !(HW_CFG_LRST | HW_CFG_SRST);
                    self.reset_registers();
                    self.regs[(HW_CFG / 4) as usize] = kept;
                } else {
                    *slot = value;
                }
            }
            PMT_CTL => {
                if value & PMT_CTL_PHY_RST != 0 {
                    self.phy.reset();
                }
                *slot = value & !(PMT_CTL_PHY_RST | PMT_CTL_READY);
            }
            DP_SEL => *slot = value & !DP_SEL_DPRDY,
            E2P_CMD => {
                // The EEPROM is blank: a read gives 0xff, so the guest finds
                // no signature, and a write changes nothing.
                *slot = value & !E2P_CMD_BUSY;
                if value & E2P_CMD_BUSY != 0 && (value >> 28) & 7 == 0 {
                    self.regs[(E2P_DATA / 4) as usize] = 0xff;
                }
            }
            MAC_CR => *slot = value & !MAC_CR_RST,
            MAC_RX | MAC_TX => *slot = value & !MAC_DISABLED,
            FCT_RX_CTL => *slot = value & !(FCT_RST | FCT_RX_DIS | FCT_RX_EMPTY),
            FCT_TX_CTL => *slot = value & !(FCT_RST | FCT_TX_DIS | FCT_TX_EMPTY),
            MII_ACC => {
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

    fn transmitting(&self) -> bool {
        self.reg(MAC_TX) & ENABLE != 0 && self.reg(FCT_TX_CTL) & FCT_EN != 0
    }

    /// The frames of one bulk OUT transfer.
    fn send(&mut self, data: &[u8]) {
        let mut at = 0;
        while at + 8 <= data.len() {
            let a = u32::from_le_bytes(data[at..at + 4].try_into().unwrap());
            let b = u32::from_le_bytes(data[at + 4..at + 8].try_into().unwrap());
            let length = (a & TX_CMD_A_LEN) as usize;
            let Some(frame) = data.get(at + 8..at + 8 + length) else {
                return;
            };
            at = (at + 8 + length).next_multiple_of(4);
            if !self.transmitting() || frame.len() < 14 {
                continue;
            }
            if a & TX_CMD_A_LSO != 0 {
                let mss = ((b >> 16) & 0x3fff) as usize;
                for piece in segment(frame, mss) {
                    self.connection.send(piece);
                }
                continue;
            }
            let mut frame = frame.to_vec();
            if a & TX_CMD_A_IPE != 0 {
                insert_ipv4_checksum(&mut frame);
            }
            if a & TX_CMD_A_TPE != 0 {
                insert_l4_checksum(&mut frame);
            }
            self.connection.send(frame);
        }
    }

    fn accepts(&self, destination: &[u8]) -> bool {
        let rfe = self.reg(RFE_CTL);
        if destination == [0xff; 6] {
            return rfe & RFE_BCAST_EN != 0;
        }
        if destination[0] & 1 != 0 {
            // The hash and perfect filters are not modelled: multicast
            // passes.
            return true;
        }
        rfe & (RFE_UCAST_EN | RFE_MCAST_EN) != 0 || destination == self.station()
    }

    fn station(&self) -> [u8; 6] {
        let low = self.reg(RX_ADDRL).to_le_bytes();
        let high = self.reg(RX_ADDRH).to_le_bytes();
        [low[0], low[1], low[2], low[3], high[0], high[1]]
    }

    fn receive(&mut self, max_length: usize) -> UsbTransfer {
        if self.reg(MAC_RX) & ENABLE == 0 || self.reg(FCT_RX_CTL) & FCT_EN == 0 {
            return UsbTransfer::Nak;
        }
        let mut taken = Vec::new();
        let mut room = max_length;
        self.connection.receive(|frame| {
            if frame.len() < 14 {
                return true;
            }
            let size = frame.len().max(60) + 4;
            let needed = (10 + size).next_multiple_of(4);
            if !taken.is_empty() && needed > room {
                return false;
            }
            room = room.saturating_sub(needed);
            taken.push(frame.to_vec());
            true
        });
        let mut out = Vec::new();
        for mut frame in taken {
            if !self.accepts(&frame[0..6]) {
                continue;
            }
            if frame.len() < 60 {
                frame.resize(60, 0);
            }
            let size = frame.len() + 4;
            out.extend((size as u32 | RX_CMD_A_ICSM).to_le_bytes());
            out.extend((u32::from(receive_sum(&frame)) << 16).to_le_bytes());
            out.extend(0u16.to_le_bytes());
            out.extend_from_slice(&frame);
            out.extend(crate::nic::fcs(&frame));
            out.resize(out.len().next_multiple_of(4), 0);
        }
        if out.is_empty() {
            return UsbTransfer::Nak;
        }
        out.truncate(max_length);
        UsbTransfer::Ack(out)
    }
}

impl UsbDevice for Lan78xx {
    fn speed(&self) -> UsbSpeed {
        UsbSpeed::High
    }

    fn reset(&mut self) {
        self.standard.reset();
        self.reset_registers();
    }

    fn control(&mut self, s: SetupPacket, data: &[u8]) -> UsbTransfer {
        let device = device_descriptor(0x0424, 0x7800, 0x0200);
        if let Some(answer) =
            self.standard
                .answer(s, &device, ["Microchip", "LAN7800", "000000000001"])
        {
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
        if index == 0 || self.standard.halted.get(index).copied().unwrap_or(true) {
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

/// The LAN7800 in a snapshot (RG7, card RC13): its device state, its
/// register file and the PHY. Frames received and not yet handed to the
/// guest are not kept, as for the LAN9514.
impl Snapshot for Lan78xx {
    fn state_id(&self) -> String {
        "usb-lan78xx".into()
    }
    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        let mut w = Writer(b"VHVL7801".to_vec());
        self.standard.save(&mut w);
        super::save_words(&mut w, &self.regs);
        self.phy.save(&mut w);
        Ok(w.0)
    }
    fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceError> {
        let mut r = Reader(bytes);
        if r.take(8)? != b"VHVL7801" {
            return Err(invalid());
        }
        let standard = Standard::restore(&mut r)?;
        let mut regs = vec![0; self.regs.len()];
        super::restore_words(&mut r, &mut regs)?;
        self.phy.restore(&mut r)?;
        r.end()?;
        self.standard = standard;
        self.regs = regs;
        Ok(())
    }
}
