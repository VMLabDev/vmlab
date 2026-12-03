//! The property channel of the VideoCore mailbox (channel 8; DESIGN.md
//! RD1): the tags that the firmware answers, as the wiki of the mailbox
//! property interface of `raspberrypi/firmware` describes them (RS3), with
//! the values of the board.
//!
//! A buffer is: its size in bytes, a code (0 in a request, `0x8000_0000`
//! when the firmware processed it), then tags, then a tag of 0. A tag is
//! its id, the size of its value buffer, a request and response code, and
//! the value buffer. The firmware writes the response into the value
//! buffer and sets the code to `0x8000_0000` with the length of the
//! response. A tag that it does not know keeps its code: it is not
//! processed.
//!
//! The framebuffer tags (`0x0004_xxxx`) go to the framebuffer of the
//! machine (`framebuffer.rs`, RD7) when it has a display. A machine without
//! one has 0 displays, and the other framebuffer tags are not processed.
//! `VCHIQ_INIT` fails, so that no VCHIQ service starts.
//!
//! The tags that the Raspberry Pi OS kernel 6.18.65-v8+ sends while it
//! boots to its root device on QEMU's `raspi4b` (RU5, measured on helios
//! with the trace event `bcm2835_mbox_property`, 2026-11-28): 0x1, 0x2,
//! 0x3, 0x10006, 0x10007, 0x30002, 0x30004, 0x30007, 0x30030, 0x30043,
//! 0x30046, 0x38001, and the framebuffer tags 0x40001, 0x40008, 0x40013,
//! 0x40014, 0x48003, 0x48004, 0x48005, 0x48008, 0x48009, 0x48013, and
//! 0x48010 (`VCHIQ_INIT`). Every tag of that list is answered, with the
//! tags that the same drivers send once a first answer succeeds.
//!
//! `vcgencmd` of the images reaches the firmware through `/dev/vcio` with
//! the tag 0x30080 (card RC9, measured: the guest sent it for
//! `vcgencmd get_throttled` on the Pi 4B): the value buffer is a status
//! word and a command string, and the firmware writes a status of 0 and
//! its answer string in their place (*from memory* of the public
//! `raspberrypi/utils` documentation of `vcgencmd`). [`Property::gencmd`]
//! answers the few commands that a machine without a VideoCore has an
//! answer for, and a firmware's "not registered" to the others.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use parking_lot::Mutex;

use super::framebuffer::Framebuffer;

/// One clock of the firmware: its id (the wiki's numbering), its rate and
/// its range in Hz.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClockInfo {
    pub id: u32,
    pub rate: u32,
    pub min: u32,
    pub max: u32,
}

/// What the firmware knows of the board.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoardInfo {
    /// The date of the firmware, as seconds since 1970.
    pub firmware_revision: u32,
    /// The revision code (the new style of the documentation: memory size,
    /// manufacturer, processor, type, revision).
    pub revision: u32,
    pub serial: u64,
    pub mac: [u8; 6],
    /// Base and size of the RAM of the ARM and of the VideoCore, below the
    /// first gigabyte.
    pub arm_memory: (u32, u32),
    pub vc_memory: (u32, u32),
    pub cmdline: String,
    pub clocks: &'static [ClockInfo],
    pub dma_channels: u32,
    /// For each pin of the firmware GPIO expander (128 and on): whether it
    /// is an output.
    pub expander_outputs: &'static [bool],
    /// The pin of the expander whose rise powers the board off, on a board
    /// whose tree has a `gpio-poweroff` on it: pin 5, `GLOBAL_SHUTDOWN`,
    /// of the Pi 400 (RS3, `bcm2711-rpi-400.dtb`; card RC7).
    pub power_off_pin: Option<u32>,
    /// Whether the firmware has the real-time clock of the Pi 5
    /// (`raspberrypi,rpi-rtc`, DESIGN.md RD1, RV5; card RC14).
    pub rtc: bool,
}

/// The registers of the real-time clock behind the RTC tags, by the
/// numbers of Linux's `rtc-rpi` (RS7, Q2): the time in seconds since 1970,
/// the alarm, whether it is pending and enabled, and the battery's charge
/// voltage, its range and its voltage in microvolts.
pub mod rtc {
    pub const TIME: u32 = 0;
    pub const ALARM: u32 = 1;
    pub const ALARM_PENDING: u32 = 2;
    pub const ALARM_ENABLE: u32 = 3;
    pub const BBAT_CHG_VOLTS: u32 = 4;
    pub const BBAT_CHG_VOLTS_MIN: u32 = 5;
    pub const BBAT_CHG_VOLTS_MAX: u32 = 6;
    pub const BBAT_VOLTS: u32 = 7;
    /// The tags that read and write one register: a value buffer of the
    /// register's number and its value.
    pub const GET: u32 = 0x0003_0087;
    pub const SET: u32 = 0x0003_8087;
}

/// What the guest wrote to the real-time clock: where its time stands
/// against the host's, and the alarm. A board with no battery charges
/// nothing and measures no voltage.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Rtc {
    /// Seconds that the guest's time is ahead of the host's.
    offset: i64,
    alarm: u32,
    alarm_enable: u32,
    charge_microvolts: u32,
}

/// The seconds since 1970 of the host.
fn host_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The clocks of the Pi 4B (*from memory*, the `vcgencmd measure_clock`
/// values of a board at rest, DESIGN.md RD1).
pub const PI4B_CLOCKS: &[ClockInfo] = &[
    clock(1, 250_000_000, 250_000_000, 250_000_000), // EMMC
    clock(2, 48_000_000, 48_000_000, 48_000_000),    // UART
    clock(3, 1_500_000_000, 600_000_000, 1_500_000_000), // ARM
    clock(4, 500_000_000, 200_000_000, 500_000_000), // CORE
    clock(5, 500_000_000, 250_000_000, 500_000_000), // V3D
    clock(6, 500_000_000, 250_000_000, 500_000_000), // H264
    clock(7, 500_000_000, 250_000_000, 500_000_000), // ISP
    clock(8, 3_200_000_000, 3_200_000_000, 3_200_000_000), // SDRAM
    clock(11, 500_000_000, 250_000_000, 500_000_000), // HEVC
    clock(12, 100_000_000, 100_000_000, 100_000_000), // EMMC2
];

/// The clocks of the Pi 5 (*from memory*, the `vcgencmd measure_clock`
/// values of a board at rest and the defaults of `config.txt` for the
/// BCM2712: the ARM at 2.4 GHz, the core at 910 MHz, V3D, the ISP and HEVC
/// at 960 MHz, the EMMC2 clock of its SD hosts at 200 MHz). It has no
/// H264 block.
pub const PI5_CLOCKS: &[ClockInfo] = &[
    clock(1, 200_000_000, 200_000_000, 200_000_000), // EMMC
    clock(2, 44_236_800, 44_236_800, 44_236_800),    // UART
    clock(3, 2_400_000_000, 1_500_000_000, 2_400_000_000), // ARM
    clock(4, 910_000_000, 500_000_000, 910_000_000), // CORE
    clock(5, 960_000_000, 500_000_000, 960_000_000), // V3D
    clock(7, 960_000_000, 500_000_000, 960_000_000), // ISP
    clock(8, 4_267_000_000, 4_267_000_000, 4_267_000_000), // SDRAM
    clock(11, 960_000_000, 500_000_000, 960_000_000), // HEVC
    clock(12, 200_000_000, 200_000_000, 200_000_000), // EMMC2
];

/// The eight pins of the expander of the Pi 4B: BT_ON, WL_ON, PWR_LED,
/// GLOBAL_RESET, VDD_SD_IO_SEL, CAM_GPIO and SD_PWR_ON are outputs, the
/// last pin an input.
pub const PI4B_EXPANDER: &[bool] = &[true, true, true, true, true, true, true, false];

/// The clocks of a Pi 3B as its firmware reports them (*from memory*, RS3:
/// the defaults of `config.txt` for the BCM2837: ARM 1.2 GHz, core 400
/// MHz, the UART at the 48 MHz of `init_uart_clock`). It has no EMMC2 and
/// no HEVC block.
pub const PI3B_CLOCKS: &[ClockInfo] = &[
    clock(1, 250_000_000, 250_000_000, 250_000_000), // EMMC
    clock(2, 48_000_000, 48_000_000, 48_000_000),    // UART
    clock(3, 1_200_000_000, 600_000_000, 1_200_000_000), // ARM
    clock(4, 400_000_000, 250_000_000, 400_000_000), // CORE
    clock(5, 300_000_000, 250_000_000, 300_000_000), // V3D
    clock(6, 300_000_000, 250_000_000, 300_000_000), // H264
    clock(7, 300_000_000, 250_000_000, 300_000_000), // ISP
    clock(8, 450_000_000, 450_000_000, 450_000_000), // SDRAM
];

/// The eight pins of the expander of the Pi 3B, as the `gpio-line-names`
/// of `bcm2710-rpi-3-b.dtb` name them: BT_ON, WL_ON, STATUS_LED, LAN_RUN,
/// CAM_GPIO0 and CAM_GPIO1 are outputs, HDMI_HPD_N and PWR_LOW_N inputs.
pub const PI3B_EXPANDER: &[bool] = &[true, true, true, true, false, true, true, false];

const fn clock(id: u32, rate: u32, min: u32, max: u32) -> ClockInfo {
    ClockInfo { id, rate, min, max }
}

/// The eight pins of the expander of the CM4 (`bcm2711-rpi-cm4.dtb`):
/// BT_ON, WL_ON, PWR_LED_OFF, ANT1, VDD_SD_IO_SEL, CAM_GPIO, SD_PWR_ON
/// and ANT2, all outputs.
pub const CM4_EXPANDER: &[bool] = &[true; 8];

/// The base of the pins of the expander.
const EXPANDER_BASE: u32 = 128;

/// The code of a buffer or of a tag that was processed.
pub const PROCESSED: u32 = 0x8000_0000;

/// The largest buffer that the channel reads.
pub const MAX_BUFFER: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct ExpanderPin {
    output: bool,
    polarity: u32,
    term_en: u32,
    term_pull_up: u32,
    state: u32,
}

/// The state behind the tags: what the guest set and reads back.
pub struct Property {
    board: BoardInfo,
    rates: BTreeMap<u32, u32>,
    clock_on: BTreeMap<u32, bool>,
    turbo: BTreeMap<u32, u32>,
    power: BTreeMap<u32, u32>,
    domains: BTreeMap<u32, u32>,
    /// Bus address of the guest-owned virtual GPIO counters.
    virtual_gpio_buffer: u32,
    expander: Vec<ExpanderPin>,
    /// The framebuffer of the display, when the machine has one.
    framebuffer: Option<Arc<Mutex<Framebuffer>>>,
    /// Every tag that a buffer carried, for the log of RU5.
    seen: BTreeSet<u32>,
    /// The guest raised the power-off pin of the board, and the machine
    /// has not taken it yet.
    power_off: bool,
    rtc: Rtc,
    /// The host's time, in seconds since 1970: the clock of the RTC tags.
    wall: fn() -> u64,
}

/// What a snapshot keeps of the channel (RG7, card RC7): what the guest set
/// through the tags, the framebuffer, and what the firmware stage of the
/// last boot made of the boot partition.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SavedProperty {
    rates: BTreeMap<u32, u32>,
    clock_on: BTreeMap<u32, bool>,
    turbo: BTreeMap<u32, u32>,
    power: BTreeMap<u32, u32>,
    domains: BTreeMap<u32, u32>,
    expander: Vec<ExpanderPin>,
    cmdline: String,
    arm_memory: (u32, u32),
    vc_memory: (u32, u32),
    power_off: bool,
    framebuffer: Option<super::framebuffer::SavedFramebuffer>,
    /// The real-time clock of the Pi 5 (RC14); a state of an older
    /// machine has none.
    #[serde(default)]
    rtc: Rtc,
    #[serde(default)]
    virtual_gpio_buffer: u32,
}

/// The words of a value buffer as little-endian bytes.
fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|word| word.to_le_bytes()).collect()
}

impl Property {
    pub fn new(board: BoardInfo) -> Self {
        let mut property = Self {
            board,
            rates: BTreeMap::new(),
            clock_on: BTreeMap::new(),
            turbo: BTreeMap::new(),
            power: BTreeMap::new(),
            domains: BTreeMap::new(),
            virtual_gpio_buffer: 0,
            expander: Vec::new(),
            framebuffer: None,
            seen: BTreeSet::new(),
            power_off: false,
            rtc: Rtc::default(),
            wall: host_seconds,
        };
        property.reset();
        property
    }

    /// The channel of a machine with a display: the framebuffer tags go to
    /// `framebuffer`.
    pub fn with_framebuffer(board: BoardInfo, framebuffer: Arc<Mutex<Framebuffer>>) -> Self {
        let mut property = Self::new(board);
        property.framebuffer = Some(framebuffer);
        property
    }

    /// The clock that the RTC tags read, in place of the host's: a test
    /// gives a fixed one.
    pub fn set_wall_clock(&mut self, wall: fn() -> u64) {
        self.wall = wall;
    }

    pub fn reset(&mut self) {
        self.rates = self
            .board
            .clocks
            .iter()
            .map(|clock| (clock.id, clock.rate))
            .collect();
        self.clock_on = self
            .board
            .clocks
            .iter()
            .map(|clock| (clock.id, true))
            .collect();
        self.turbo.clear();
        self.power.clear();
        self.domains.clear();
        self.virtual_gpio_buffer = 0;
        self.expander = self
            .board
            .expander_outputs
            .iter()
            .map(|output| ExpanderPin {
                output: *output,
                ..ExpanderPin::default()
            })
            .collect();
        if let Some(framebuffer) = &self.framebuffer {
            framebuffer.lock().reset();
        }
        self.power_off = false;
    }

    /// Whether the guest raised the board's power-off pin since the last
    /// call: the machine ends as at a power-off.
    pub fn take_power_off(&mut self) -> bool {
        std::mem::take(&mut self.power_off)
    }

    /// A pin of the expander took `state`: the board's power-off pin going
    /// high is a power-off.
    fn pin_set(&mut self, gpio: u32, state: u32) {
        let pin = gpio.wrapping_sub(EXPANDER_BASE);
        if state == 1 && self.board.power_off_pin == Some(pin) {
            log::info!("raspi mailbox: the guest raised the power-off pin {gpio}");
            self.power_off = true;
        }
    }

    pub fn save(&self) -> SavedProperty {
        SavedProperty {
            rates: self.rates.clone(),
            clock_on: self.clock_on.clone(),
            turbo: self.turbo.clone(),
            power: self.power.clone(),
            domains: self.domains.clone(),
            expander: self.expander.clone(),
            cmdline: self.board.cmdline.clone(),
            arm_memory: self.board.arm_memory,
            vc_memory: self.board.vc_memory,
            power_off: self.power_off,
            framebuffer: self.framebuffer.as_ref().map(|fb| fb.lock().save()),
            rtc: self.rtc,
            virtual_gpio_buffer: self.virtual_gpio_buffer,
        }
    }

    /// Put back what [`Property::save`] kept, on a channel of the same
    /// board: its clocks and its expander have the board's shape. Nothing
    /// changes when the state is refused.
    pub fn restore(&mut self, saved: SavedProperty) -> Result<(), String> {
        let known = |id: &u32| self.clock(*id).is_some();
        if !saved.rates.keys().all(known) || !saved.clock_on.keys().all(known) {
            return Err("the state names a clock this board does not have".into());
        }
        if saved.expander.len() != self.board.expander_outputs.len() {
            return Err("the state has another count of expander pins".into());
        }
        let collections = saved.turbo.len() + saved.power.len() + saved.domains.len();
        if collections > 3 * 64 || saved.cmdline.len() > MAX_BUFFER {
            return Err("the state is larger than the channel keeps".into());
        }
        match (&self.framebuffer, saved.framebuffer) {
            (Some(framebuffer), Some(state)) => framebuffer.lock().restore(state)?,
            (None, None) => {}
            _ => return Err("the state and the machine differ in their display".into()),
        }
        self.rates = saved.rates;
        self.clock_on = saved.clock_on;
        self.turbo = saved.turbo;
        self.power = saved.power;
        self.domains = saved.domains;
        self.expander = saved.expander;
        self.board.cmdline = saved.cmdline;
        self.board.arm_memory = saved.arm_memory;
        self.board.vc_memory = saved.vc_memory;
        self.power_off = saved.power_off;
        self.rtc = saved.rtc;
        self.virtual_gpio_buffer = saved.virtual_gpio_buffer;
        Ok(())
    }

    /// What the firmware stage of the machine made of the boot partition at
    /// the last power-on or reset (phase raspi, RF9): the command line and
    /// where the memory of the ARM and of the VideoCore is.
    pub fn set_boot(&mut self, cmdline: String, arm_memory: (u32, u32), vc_memory: (u32, u32)) {
        self.board.cmdline = cmdline;
        self.board.arm_memory = arm_memory;
        self.board.vc_memory = vc_memory;
    }

    /// The board as the tags report it.
    pub fn board(&self) -> &BoardInfo {
        &self.board
    }

    /// The tags that the guest sent since the machine was built.
    pub fn seen(&self) -> &BTreeSet<u32> {
        &self.seen
    }

    fn clock(&self, id: u32) -> Option<&ClockInfo> {
        self.board.clocks.iter().find(|clock| clock.id == id)
    }

    fn pin(&mut self, gpio: u32) -> Option<&mut ExpanderPin> {
        gpio.checked_sub(EXPANDER_BASE)
            .and_then(|index| self.expander.get_mut(index as usize))
    }

    /// The response to one tag, or `None` when it is not processed.
    /// `request` is the value buffer as the guest wrote it.
    pub fn answer(&mut self, tag: u32, request: &[u8]) -> Option<Vec<u8>> {
        let word = |index: usize| {
            request
                .get(index * 4..index * 4 + 4)
                .map_or(0, |bytes| u32::from_le_bytes(bytes.try_into().unwrap()))
        };
        let (id, value) = (word(0), word(1));
        // The display-independent tags in the framebuffer group.
        match tag {
            // Linux's brcmvirt-gpio allocates the buffer itself and writes
            // the LED counters directly to guest RAM. Zero signals success.
            0x0004_8020 if request.len() >= 4 => {
                self.virtual_gpio_buffer = id;
                return Some(words(&[0]));
            }
            0x0004_0010 if request.len() >= 4 => {
                return Some(words(&[self.virtual_gpio_buffer]));
            }
            // VCHIQ_INIT returns the slot address, which signals failure.
            0x0004_8010 => return Some(request.get(..4).unwrap_or_default().to_vec()),
            _ => {}
        }
        if tag >> 16 == 4 {
            return match &self.framebuffer {
                Some(framebuffer) => framebuffer.lock().answer(tag, request),
                // No display: unanswered, `bcm2708_fb` would take what its
                // buffer held as the count, and draw through buffers that
                // were never allocated.
                None if tag == 0x0004_0013 => Some(words(&[0])),
                None => None,
            };
        }
        Some(match tag {
            // Firmware revision, variant ("start") and hash.
            0x0000_0001 => words(&[self.board.firmware_revision]),
            0x0000_0002 => words(&[1]),
            0x0000_0003 => vec![0; 20],
            // Board model, revision, MAC address, serial number.
            0x0001_0001 => words(&[0]),
            0x0001_0002 => words(&[self.board.revision]),
            0x0001_0003 => self.board.mac.to_vec(),
            0x0001_0004 => self.board.serial.to_le_bytes().to_vec(),
            0x0001_0005 => words(&[self.board.arm_memory.0, self.board.arm_memory.1]),
            0x0001_0006 => words(&[self.board.vc_memory.0, self.board.vc_memory.1]),
            // The clocks: (parent, id), the parent 0.
            0x0001_0007 => words(
                &self
                    .board
                    .clocks
                    .iter()
                    .flat_map(|clock| [0, clock.id])
                    .collect::<Vec<_>>(),
            ),
            // Power of a device: bit 0 on, bit 1 "no such device".
            0x0002_0001 => {
                let state = if id <= 8 {
                    self.power.get(&id).copied().unwrap_or(0)
                } else {
                    2
                };
                words(&[id, state])
            }
            0x0002_0002 => words(&[id, 0]),
            0x0002_8001 => {
                if id > 8 {
                    words(&[id, 2])
                } else {
                    self.power.insert(id, value & 1);
                    words(&[id, value & 1])
                }
            }
            // Clocks: state, rate, range, turbo.
            0x0003_0001 => {
                let state = match self.clock(id) {
                    Some(_) => u32::from(self.clock_on.get(&id).copied().unwrap_or(true)),
                    None => 2,
                };
                words(&[id, state])
            }
            0x0003_8001 => {
                if self.clock(id).is_none() {
                    words(&[id, 2])
                } else {
                    self.clock_on.insert(id, value & 1 != 0);
                    words(&[id, value & 1])
                }
            }
            0x0003_0002 | 0x0003_0047 => words(&[id, self.rates.get(&id).copied().unwrap_or(0)]),
            0x0003_8002 => match self.clock(id).copied() {
                Some(clock) => {
                    let rate = value.clamp(clock.min, clock.max);
                    self.rates.insert(id, rate);
                    words(&[id, rate])
                }
                None => words(&[id, 0]),
            },
            0x0003_0004 => words(&[id, self.clock(id).map_or(0, |clock| clock.max)]),
            0x0003_0007 => words(&[id, self.clock(id).map_or(0, |clock| clock.min)]),
            0x0003_0009 => words(&[id, self.turbo.get(&id).copied().unwrap_or(0)]),
            0x0003_8009 => {
                self.turbo.insert(id, value & 1);
                words(&[id, value & 1])
            }
            // Voltages in microvolts: the core, then the SDRAM rails.
            0x0003_0003 | 0x0003_0005 | 0x0003_0008 | 0x0003_8003 => {
                let microvolts = match id {
                    1 => 850_000,
                    2..=4 => 1_100_000,
                    _ => 0,
                };
                words(&[id, microvolts])
            }
            // Temperature in millidegrees, and the limit.
            0x0003_0006 => words(&[id, 45_000]),
            0x0003_000a => words(&[id, 85_000]),
            // Throttled: never.
            0x0003_0046 => words(&[0]),
            // The power domains of `raspberrypi,bcm2835-power`.
            0x0003_0030 => words(&[id, self.domains.get(&id).copied().unwrap_or(0)]),
            0x0003_8030 => {
                self.domains.insert(id, value & 1);
                words(&[id, value & 1])
            }
            // The firmware GPIO expander: the first word of a response is
            // the status, 0 for success.
            0x0003_0041 => match self.pin(id) {
                Some(pin) => words(&[0, pin.state]),
                None => words(&[1, 0]),
            },
            0x0003_8041 => match self.pin(id) {
                Some(pin) => {
                    pin.state = value & 1;
                    self.pin_set(id, value & 1);
                    words(&[0, value & 1])
                }
                None => words(&[1, 0]),
            },
            0x0003_0043 => match self.pin(id) {
                Some(pin) => words(&[
                    0,
                    u32::from(pin.output),
                    pin.polarity,
                    pin.term_en,
                    pin.term_pull_up,
                ]),
                None => words(&[1, 0, 0, 0, 0]),
            },
            0x0003_8043 => {
                let (polarity, term_en, term_pull_up, state) = (word(2), word(3), word(4), word(5));
                match self.pin(id) {
                    Some(pin) => {
                        *pin = ExpanderPin {
                            output: value != 0,
                            polarity,
                            term_en,
                            term_pull_up,
                            state: state & 1,
                        };
                        if value != 0 {
                            self.pin_set(id, state & 1);
                        }
                        words(&[0, value, polarity, term_en, term_pull_up, state & 1])
                    }
                    None => words(&[1, value, polarity, term_en, term_pull_up, state]),
                }
            }
            // OTP: the customer rows read 0, and a write is not processed.
            0x0003_0021 => {
                let count = word(1).min(8);
                let mut values = vec![word(0), count];
                values.extend(std::iter::repeat_n(0, count as usize));
                words(&values)
            }
            // The DMA channels that the ARM may use: the mask of the
            // board's device tree (`brcm,dma-channel-mask`).
            0x0006_0001 => words(&[self.board.dma_channels]),
            // The command line, with its terminating zero.
            0x0005_0001 => {
                let mut bytes = self.board.cmdline.clone().into_bytes();
                bytes.push(0);
                bytes
            }
            // The real-time clock of the Pi 5 (RV5): the guest's time runs
            // with the host's from where the guest set it. A reset keeps
            // it, as the battery would.
            rtc::GET | rtc::SET if self.board.rtc => {
                let now = (self.wall)() as i64;
                if tag == rtc::SET {
                    match id {
                        rtc::TIME => self.rtc.offset = i64::from(value) - now,
                        rtc::ALARM => self.rtc.alarm = value,
                        rtc::ALARM_ENABLE => self.rtc.alarm_enable = value & 1,
                        rtc::BBAT_CHG_VOLTS => self.rtc.charge_microvolts = value,
                        // A write of 1 to the pending flag clears it, and
                        // it is never set: the alarm wakes nothing here.
                        rtc::ALARM_PENDING => {}
                        _ => return Some(words(&[id, value])),
                    }
                }
                let value = match id {
                    rtc::TIME => (now + self.rtc.offset).clamp(0, i64::from(u32::MAX)) as u32,
                    rtc::ALARM => self.rtc.alarm,
                    rtc::ALARM_ENABLE => self.rtc.alarm_enable,
                    rtc::BBAT_CHG_VOLTS => self.rtc.charge_microvolts,
                    rtc::ALARM_PENDING
                    | rtc::BBAT_CHG_VOLTS_MIN
                    | rtc::BBAT_CHG_VOLTS_MAX
                    | rtc::BBAT_VOLTS => 0,
                    _ => value,
                };
                words(&[id, value])
            }
            // The xHCI reset and the reboot notifications are accepted.
            0x0003_0058 => request.get(..4).unwrap_or_default().to_vec(),
            0x0003_0048 => Vec::new(),
            // vcgencmd: a status word, then the command; a status of 0,
            // then the answer, both strings ending in a zero byte.
            0x0003_0080 => {
                let text = request.get(4..).unwrap_or_default();
                let text = &text[..text.iter().position(|b| *b == 0).unwrap_or(text.len())];
                let mut bytes = words(&[0]);
                bytes.extend_from_slice(self.gencmd(&String::from_utf8_lossy(text)).as_bytes());
                bytes.push(0);
                bytes
            }
            _ => return None,
        })
    }

    /// The answer of the firmware to a `vcgencmd` command: the throttle
    /// state of 0x30046 (never throttled), the temperature of 0x30006, the
    /// memory split of 0x10005 and 0x10006, and the firmware's error for a
    /// command it has not registered.
    fn gencmd(&self, command: &str) -> String {
        let mut words = command.split_whitespace();
        match (words.next(), words.next()) {
            (Some("get_throttled"), _) => "throttled=0x0".into(),
            (Some("measure_temp"), _) => "temp=45.0'C".into(),
            (Some("get_mem"), Some("arm")) => format!("arm={}M", self.board.arm_memory.1 >> 20),
            (Some("get_mem"), Some("gpu")) => format!("gpu={}M", self.board.vc_memory.1 >> 20),
            _ => "error=1 error_msg=\"Command not registered\"".into(),
        }
    }

    /// Process the buffer `bytes` in place. `false`: the buffer is not a
    /// request.
    pub fn process(&mut self, bytes: &mut [u8]) -> bool {
        let word = |bytes: &[u8], at: usize| {
            bytes
                .get(at..at + 4)
                .map(|slice| u32::from_le_bytes(slice.try_into().unwrap()))
        };
        if bytes.len() < 12 || word(bytes, 4) != Some(0) {
            return false;
        }
        let mut at = 8;
        while let Some(tag) = word(bytes, at) {
            if tag == 0 {
                break;
            }
            let (Some(size), Some(_code)) = (word(bytes, at + 4), word(bytes, at + 8)) else {
                break;
            };
            let value = at + 12;
            let Some(end) = value
                .checked_add(size as usize)
                .filter(|end| *end <= bytes.len())
            else {
                break;
            };
            if self.seen.insert(tag) {
                log::debug!("raspi mailbox: the guest sent the tag {tag:#010x}");
            }
            match self.answer(tag, &bytes[value..end]) {
                Some(response) => {
                    let count = response.len().min(size as usize);
                    bytes[value..value + count].copy_from_slice(&response[..count]);
                    let code = PROCESSED | response.len() as u32;
                    bytes[at + 8..at + 12].copy_from_slice(&code.to_le_bytes());
                }
                None => {
                    log::info!("raspi mailbox: tag {tag:#010x} is not processed");
                }
            }
            at = value + (size as usize).next_multiple_of(4);
        }
        bytes[4..8].copy_from_slice(&PROCESSED.to_le_bytes());
        true
    }
}

/// The revision code of a board (the new style of the Raspberry Pi
/// documentation of revision codes, RS3): bit 23 says new style, then the
/// memory size, the manufacturer, the processor, the type and the revision.
pub fn revision_code(memory_mib: u64, processor: u32, board_type: u32, revision: u32) -> u32 {
    let size = match memory_mib {
        0..=256 => 0,
        257..=512 => 1,
        513..=1024 => 2,
        1025..=2048 => 3,
        2049..=4096 => 4,
        4097..=8192 => 5,
        _ => 6,
    };
    1 << 23 | size << 20 | processor << 12 | board_type << 4 | revision
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board() -> BoardInfo {
        BoardInfo {
            firmware_revision: 1_795_632_315,
            revision: revision_code(4096, 3, 0x11, 5),
            serial: 0x1000_0000_cafe_f00d,
            mac: [0xdc, 0xa6, 0x32, 1, 2, 3],
            arm_memory: (0, 0x3c00_0000),
            vc_memory: (0x3c00_0000, 0x0400_0000),
            cmdline: "console=ttyAMA0".into(),
            clocks: PI4B_CLOCKS,
            dma_channels: 0x7f5,
            expander_outputs: PI4B_EXPANDER,
            power_off_pin: None,
            rtc: false,
        }
    }

    /// A buffer of one tag with a value buffer of `size` bytes.
    fn buffer(tag: u32, size: u32, values: &[u32]) -> Vec<u8> {
        let mut words = vec![0, 0, tag, size, (values.len() * 4) as u32];
        let mut value = values.to_vec();
        value.resize(size as usize / 4, 0);
        words.extend(value);
        words.push(0);
        words[0] = (words.len() * 4) as u32;
        super::words(&words)
    }

    fn read(bytes: &[u8], word: usize) -> u32 {
        u32::from_le_bytes(bytes[word * 4..word * 4 + 4].try_into().unwrap())
    }

    #[test]
    fn virtual_gpio_registers_a_guest_buffer_without_a_display() {
        let mut property = Property::new(board());
        let mut message = buffer(0x0004_8020, 4, &[0xc123_4000]);
        assert!(property.process(&mut message));
        assert_eq!(read(&message, 4), PROCESSED | 4);
        assert_eq!(read(&message, 5), 0);

        let saved = property.save();
        property.reset();
        let get_buffer = |property: &mut Property| {
            let mut message = buffer(0x0004_0010, 4, &[]);
            assert!(property.process(&mut message));
            assert_eq!(read(&message, 4), PROCESSED | 4);
            read(&message, 5)
        };
        assert_eq!(get_buffer(&mut property), 0);
        property.restore(saved).unwrap();
        assert_eq!(get_buffer(&mut property), 0xc123_4000);
    }

    #[test]
    fn the_revision_code_of_a_4b_with_4_gib() {
        assert_eq!(revision_code(4096, 3, 0x11, 5), 0x00c0_3115);
        assert_eq!(revision_code(1024, 3, 0x11, 4), 0x00a0_3114);
    }

    #[test]
    fn vcgencmd_is_answered_through_its_tag() {
        let mut property = Property::new(board());
        let ask = |property: &mut Property, command: &str| {
            let mut value = vec![0u8; 4];
            value.extend_from_slice(command.as_bytes());
            value.resize(64, 0);
            let values: Vec<u32> = value
                .chunks(4)
                .map(|w| u32::from_le_bytes(w.try_into().unwrap()))
                .collect();
            let mut bytes = buffer(0x0003_0080, 64, &values);
            assert!(property.process(&mut bytes));
            let code = u32::from_le_bytes(bytes[16..20].try_into().unwrap());
            assert_eq!(code & PROCESSED, PROCESSED);
            assert_eq!(&bytes[20..24], &[0; 4], "a status of 0");
            let text = &bytes[24..];
            String::from_utf8_lossy(&text[..text.iter().position(|b| *b == 0).unwrap()])
                .into_owned()
        };
        assert_eq!(ask(&mut property, "get_throttled"), "throttled=0x0");
        assert_eq!(ask(&mut property, "measure_temp"), "temp=45.0'C");
        assert_eq!(ask(&mut property, "get_mem arm"), "arm=960M");
        assert_eq!(ask(&mut property, "get_mem gpu"), "gpu=64M");
        assert_eq!(
            ask(&mut property, "codec_enabled H264"),
            "error=1 error_msg=\"Command not registered\""
        );
    }

    #[test]
    fn a_known_tag_is_answered_and_an_unknown_one_is_not_processed() {
        let mut property = Property::new(board());
        let mut bytes = buffer(0x0001_0002, 4, &[]);
        assert!(property.process(&mut bytes));
        assert_eq!(read(&bytes, 1), PROCESSED);
        assert_eq!(read(&bytes, 4), PROCESSED | 4);
        assert_eq!(read(&bytes, 5), 0x00c0_3115);
        let mut bytes = buffer(0x0004_0001, 8, &[16]);
        assert!(property.process(&mut bytes));
        assert_eq!(read(&bytes, 1), PROCESSED);
        assert_eq!(read(&bytes, 4), 4);
        assert_eq!(read(&bytes, 5), 16);
        // A response buffer is never a request.
        assert!(!property.process(&mut bytes));
        assert!(property.seen().contains(&0x0004_0001));
    }

    #[test]
    fn the_clocks_and_the_expander_keep_what_the_guest_sets() {
        let mut property = Property::new(board());
        let mut bytes = buffer(0x0003_8002, 12, &[3, 900_000_000, 0]);
        property.process(&mut bytes);
        assert_eq!(read(&bytes, 6), 900_000_000);
        let mut bytes = buffer(0x0003_0002, 8, &[3]);
        property.process(&mut bytes);
        assert_eq!(read(&bytes, 6), 900_000_000);
        // Above the range is the top of the range.
        let mut bytes = buffer(0x0003_8002, 12, &[3, 4_000_000_000, 0]);
        property.process(&mut bytes);
        assert_eq!(read(&bytes, 6), 1_500_000_000);

        let mut bytes = buffer(0x0003_0043, 20, &[130]);
        property.process(&mut bytes);
        assert_eq!((read(&bytes, 5), read(&bytes, 6)), (0, 1));
        let mut bytes = buffer(0x0003_8041, 8, &[130, 1]);
        property.process(&mut bytes);
        assert_eq!(read(&bytes, 5), 0);
        let mut bytes = buffer(0x0003_0041, 8, &[130]);
        property.process(&mut bytes);
        assert_eq!((read(&bytes, 5), read(&bytes, 6)), (0, 1));
        // A pin that the expander does not have fails.
        let mut bytes = buffer(0x0003_0041, 8, &[140]);
        property.process(&mut bytes);
        assert_eq!(read(&bytes, 5), 1);
        property.reset();
        let mut bytes = buffer(0x0003_0041, 8, &[130]);
        property.process(&mut bytes);
        assert_eq!(read(&bytes, 6), 0);
    }

    #[test]
    fn a_snapshot_keeps_what_the_guest_set_and_the_boot_and_refuses_another_board() {
        let mut property = Property::new(board());
        for (tag, size, values) in [
            (0x0003_8002, 12, &[3u32, 900_000_000, 0][..]),
            (0x0003_8001, 8, &[4, 0]),
            (0x0002_8001, 8, &[3, 1]),
            (0x0003_8030, 8, &[6, 1]),
            (0x0003_8041, 8, &[130, 1]),
        ] {
            property.process(&mut buffer(tag, size, values));
        }
        property.set_boot(
            "root=/dev/mmcblk0p2".into(),
            (0, 0x3b40_0000),
            (0x3b40_0000, 0x4c0_0000),
        );
        let saved = property.save();
        let bytes = serde_json::to_vec(&saved).unwrap();
        let mut other = Property::new(board());
        other
            .restore(serde_json::from_slice(&bytes).unwrap())
            .unwrap();
        assert_eq!(other.save(), saved);
        for (tag, values, word, expected) in [
            (0x0003_0002, &[3u32][..], 6, 900_000_000),
            (0x0003_0001, &[4], 6, 0),
            (0x0002_0001, &[3], 6, 1),
            (0x0003_0030, &[6], 6, 1),
            (0x0003_0041, &[130], 6, 1),
            (0x0001_0005, &[], 6, 0x3b40_0000),
        ] {
            let mut bytes = buffer(tag, 8, values);
            other.process(&mut bytes);
            assert_eq!(read(&bytes, word), expected, "{tag:#x}");
        }
        let mut bytes = buffer(0x0005_0001, 64, &[]);
        other.process(&mut bytes);
        assert!(bytes[20..].starts_with(b"root=/dev/mmcblk0p2\0"));
        // A clock or an expander of another board is refused, and nothing
        // changes.
        let mut pi3b = board();
        pi3b.clocks = PI3B_CLOCKS;
        let mut wrong = Property::new(pi3b);
        assert!(wrong.restore(saved.clone()).is_err());
        let mut short = board();
        short.expander_outputs = &[true; 4];
        let mut wrong = Property::new(short);
        let before = wrong.save();
        assert!(wrong.restore(saved).is_err());
        assert_eq!(wrong.save(), before);
    }

    #[test]
    fn the_power_off_pin_of_a_pi_400_ends_the_machine_when_it_rises() {
        let mut info = board();
        info.power_off_pin = Some(5);
        let mut property = Property::new(info);
        // `gpio-poweroff` takes its pin as an output, low, as it probes.
        property.process(&mut buffer(0x0003_8043, 24, &[133, 1, 0, 0, 0, 0]));
        assert!(!property.take_power_off());
        // Another pin rising is nothing.
        property.process(&mut buffer(0x0003_8041, 8, &[130, 1]));
        assert!(!property.take_power_off());
        // The pin rising is a power-off, taken once.
        property.process(&mut buffer(0x0003_8041, 8, &[133, 1]));
        assert!(property.take_power_off());
        assert!(!property.take_power_off());
        // As an output in one configuration message too.
        property.process(&mut buffer(0x0003_8043, 24, &[133, 1, 0, 0, 0, 1]));
        assert!(property.take_power_off());
        // A board without the pin has none.
        let mut property = Property::new(board());
        property.process(&mut buffer(0x0003_8041, 8, &[133, 1]));
        assert!(!property.take_power_off());
    }

    #[test]
    fn the_framebuffer_tags_go_to_the_framebuffer_as_bcm2708_fb_sends_them() {
        use vm_memory::GuestAddress;
        let memory =
            crate::GuestMemory::from_ranges(&[(GuestAddress(0x3c00_0000), 0x0400_0000)]).unwrap();
        let framebuffer = Arc::new(Mutex::new(Framebuffer::new(
            memory,
            0x3fff_ffff,
            0xc000_0000,
            (0x3c00_0000, 0x0400_0000),
            (1024, 768),
        )));
        let mut property = Property::with_framebuffer(board(), framebuffer.clone());
        let mut bytes = buffer(0x0004_0013, 4, &[]);
        property.process(&mut bytes);
        assert_eq!(read(&bytes, 5), 1);
        // The list of `bcm2708_fb_set_par` with a buffer of its own.
        let base = 0xc100_0000u32;
        let mut words = vec![
            0,
            0,
            0x0004_8003,
            8,
            8,
            1024,
            768,
            0x0004_8004,
            8,
            8,
            1024,
            768,
            0x0004_8005,
            4,
            4,
            16,
            0x0004_8009,
            8,
            8,
            0,
            0,
            0x0004_0001,
            8,
            8,
            base,
            1024 * 768 * 2,
            0x0004_8008,
            4,
            4,
            2048,
            0,
        ];
        words[0] = 4 * words.len() as u32;
        let mut bytes = super::words(&words);
        assert!(property.process(&mut bytes));
        for tag_code in [4, 9, 14, 18, 23, 28] {
            assert_eq!(
                read(&bytes, tag_code) & PROCESSED,
                PROCESSED,
                "word {tag_code}"
            );
        }
        assert_eq!(read(&bytes, 24), base);
        assert_eq!(read(&bytes, 29), 2048);
        assert_eq!(framebuffer.lock().base(), Some(base));
        // A reset of the channel forgets the buffer.
        property.reset();
        assert_eq!(framebuffer.lock().base(), None);
        // Without a display: no display, and the other tags unprocessed.
        let mut property = Property::new(board());
        let mut bytes = buffer(0x0004_0013, 4, &[7]);
        property.process(&mut bytes);
        assert_eq!(read(&bytes, 5), 0);
        let mut bytes = buffer(0x0004_0003, 8, &[]);
        property.process(&mut bytes);
        assert_eq!(read(&bytes, 4), 0);
    }

    #[test]
    fn a_short_value_buffer_takes_what_fits_and_the_full_length_is_reported() {
        let mut property = Property::new(board());
        let mut bytes = buffer(0x0005_0001, 8, &[]);
        property.process(&mut bytes);
        assert_eq!(read(&bytes, 4), PROCESSED | 16);
        assert_eq!(&bytes[20..28], b"console=");
        assert_eq!(read(&bytes, 7), 0);
    }

    /// RC5: `NOTIFY_XHCI_RESET` with the VL805's address (bus 1, device 0,
    /// function 0) succeeds, its value as it came: the quirk of the
    /// guest's `xhci-pci` and the `raspberrypi,firmware-reset` line of the
    /// `usb@0,0` node both send it before the xHCI driver binds.
    #[test]
    fn the_xhci_reset_notification_succeeds() {
        let mut property = Property::new(board());
        let mut bytes = buffer(0x0003_0058, 4, &[1 << 20]);
        assert!(property.process(&mut bytes));
        assert_eq!(read(&bytes, 1), PROCESSED);
        assert_eq!(read(&bytes, 4), PROCESSED | 4);
        assert_eq!(read(&bytes, 5), 1 << 20);
    }

    /// RC14, RV5: the RTC tags of the Pi 5 read the host's clock until the
    /// guest sets the time, then run on from there; the alarm is kept, a
    /// snapshot carries both, and a board without the clock does not
    /// process the tags.
    #[test]
    fn the_rtc_tags_of_the_pi_5_keep_the_time_the_guest_set() {
        fn wall() -> u64 {
            1_800_000_000
        }
        fn later() -> u64 {
            1_800_000_100
        }
        let mut pi5 = board();
        pi5.rtc = true;
        let mut property = Property::new(pi5.clone());
        property.set_wall_clock(wall);
        let ask = |property: &mut Property, tag: u32, values: &[u32]| {
            let mut bytes = buffer(tag, 8, values);
            assert!(property.process(&mut bytes));
            assert_eq!(read(&bytes, 4), PROCESSED | 8, "{tag:#x} {values:?}");
            (read(&bytes, 5), read(&bytes, 6))
        };
        assert_eq!(
            ask(&mut property, rtc::GET, &[rtc::TIME]),
            (rtc::TIME, 1_800_000_000)
        );
        // The guest sets the time 1000 s ahead; it runs with the host's.
        assert_eq!(
            ask(&mut property, rtc::SET, &[rtc::TIME, 1_800_001_000]),
            (rtc::TIME, 1_800_001_000)
        );
        property.set_wall_clock(later);
        assert_eq!(
            ask(&mut property, rtc::GET, &[rtc::TIME]),
            (rtc::TIME, 1_800_001_100)
        );
        // The alarm and its enable are kept; nothing is ever pending, and
        // a board with no battery measures none.
        ask(&mut property, rtc::SET, &[rtc::ALARM, 1_800_002_000]);
        ask(&mut property, rtc::SET, &[rtc::ALARM_ENABLE, 1]);
        ask(&mut property, rtc::SET, &[rtc::ALARM_PENDING, 1]);
        assert_eq!(ask(&mut property, rtc::GET, &[rtc::ALARM]).1, 1_800_002_000);
        assert_eq!(ask(&mut property, rtc::GET, &[rtc::ALARM_ENABLE]).1, 1);
        assert_eq!(ask(&mut property, rtc::GET, &[rtc::ALARM_PENDING]).1, 0);
        assert_eq!(ask(&mut property, rtc::GET, &[rtc::BBAT_VOLTS]).1, 0);
        // A reset keeps the clock, as its battery would; a snapshot carries it.
        property.reset();
        assert_eq!(ask(&mut property, rtc::GET, &[rtc::TIME]).1, 1_800_001_100);
        let saved = property.save();
        let mut other = Property::new(pi5);
        other.set_wall_clock(later);
        other.restore(saved).unwrap();
        assert_eq!(ask(&mut other, rtc::GET, &[rtc::TIME]).1, 1_800_001_100);
        assert_eq!(ask(&mut other, rtc::GET, &[rtc::ALARM]).1, 1_800_002_000);
        // The Pi 4B has no such clock: the tag keeps its request code.
        let mut pi4b = Property::new(board());
        let mut bytes = buffer(rtc::GET, 8, &[rtc::TIME]);
        assert!(pi4b.process(&mut bytes));
        assert_eq!(read(&bytes, 4), 4);
    }
}
