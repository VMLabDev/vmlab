//! The framebuffer of the VideoCore as the mailbox property channel gives
//! it (DESIGN.md RD7): the framebuffer tags (`0x0004_xxxx`) and the frame
//! that the native frame protocol shows.
//!
//! The guest sets a mode through the tags: the physical size, the virtual
//! size, the depth (8 with the palette, 16, 24 or 32 bits per pixel), the
//! pixel order, the alpha mode, the pitch and the virtual offset. Then it
//! allocates the buffer. A request that names a buffer (a base and a size,
//! as `bcm2708_fb` sends with `SET_PITCH` since the firmware of 2019) gets
//! that buffer; a request without one gets a buffer at the start of the
//! VideoCore's part of RAM (`gpu_mem`). The address in an answer carries the
//! bus alias of the board. The scan-out reads the buffer from guest RAM each
//! time a frame is asked for, and turns it into XRGB8888; tiles that did not
//! change since the last frame are no damage.
//!
//! Sources: RS3, the wiki of the mailbox property interface of
//! `raspberrypi/firmware` (the tags and their value buffers); RS6, QEMU
//! 11.1.3's `raspi4b` through qtest (`docs/hwref/raspi4b-devices-oracle.json`,
//! the run `framebuffer`); RS7, QEMU's `hw/display/bcm2835_fb.c` and
//! `hw/misc/bcm2835_property.c` (the defaults, the clipping of a mode, the
//! pixel formats) and Linux's `drivers/video/fbdev/bcm2708_fb.c` (the tags
//! that the Raspberry Pi kernel sends, the buffer that it allocates, and the
//! display settings it reads), all read and not copied.

use vm_memory::{Bytes, GuestAddress};

use crate::GuestMemory;
use crate::display::{Frame, Mode, PixelFormat};

/// The size of the first mode when nothing chose one (RD7).
pub const DEFAULT_SIZE: (u32, u32) = (1024, 768);
/// The depth of the first mode: `framebuffer_depth` of `config.txt` is 16
/// unless it is set (RS3).
pub const DEFAULT_DEPTH: u32 = 16;
/// The largest width and height that a mode is clipped to.
pub const MAX_SIZE: (u32, u32) = (4096, 4096);
/// The largest pitch that the guest may set: a row of the widest mode at
/// 32 bits. With [`MAX_SIZE`] it keeps a buffer within 64 MiB.
pub const MAX_PITCH: u32 = MAX_SIZE.0 * 4;
/// The size that a width or height of 0 becomes, as QEMU's (RS6).
const SMALL_SIZE: (u32, u32) = (592, 488);
/// The pixel order: 1 is RGB (red in the low byte of a 32-bit pixel, in
/// the top bits of a 16-bit one), 0 is BGR.
const RGB: u32 = 1;
/// The alpha mode that the firmware starts in: alpha is ignored.
const ALPHA_IGNORED: u32 = 2;
/// The damage tile of the scan-out.
const TILE: (u32, u32) = (16, 16);

/// A mode as the tags set it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Config {
    pub width: u32,
    pub height: u32,
    pub virtual_width: u32,
    pub virtual_height: u32,
    pub depth: u32,
    pub pixel_order: u32,
    pub alpha_mode: u32,
    pub x_offset: u32,
    pub y_offset: u32,
    pub pitch: u32,
}

impl Config {
    fn new(size: (u32, u32)) -> Self {
        let mut config = Self {
            width: size.0,
            height: size.1,
            virtual_width: size.0,
            virtual_height: size.1,
            depth: DEFAULT_DEPTH,
            pixel_order: RGB,
            alpha_mode: ALPHA_IGNORED,
            x_offset: 0,
            y_offset: 0,
            pitch: 0,
        };
        config.clip();
        config
    }

    /// The bytes of a row of the wider of the two sizes.
    fn natural_pitch(&self) -> u32 {
        self.width.max(self.virtual_width) * (self.depth / 8)
    }

    /// The bytes of the buffer.
    pub fn size(&self) -> u32 {
        let size = u64::from(self.height.max(self.virtual_height)) * u64::from(self.pitch);
        u32::try_from(size).unwrap_or(u32::MAX)
    }

    /// Whether a mode is one that the tags can set: in range as `clip`
    /// leaves it, with a pitch from a row to [`MAX_PITCH`]. A snapshot is
    /// checked with it (RG7).
    fn valid(&self) -> bool {
        let mut clipped = *self;
        clipped.clip();
        clipped.pitch = self.pitch;
        clipped == *self
            && matches!(self.depth, 8 | 16 | 24 | 32)
            && (self.natural_pitch()..=MAX_PITCH).contains(&self.pitch)
    }

    /// Bring a mode into range, as the firmware does with what it is given,
    /// and compute its pitch.
    fn clip(&mut self) {
        let fit = |value: u32, max: u32, zero: u32| match value {
            0 => zero,
            value => value.min(max),
        };
        self.width = fit(self.width, MAX_SIZE.0, SMALL_SIZE.0);
        self.height = fit(self.height, MAX_SIZE.1, SMALL_SIZE.1);
        self.virtual_width = fit(self.virtual_width, MAX_SIZE.0, self.width);
        self.virtual_height = fit(self.virtual_height, MAX_SIZE.1, self.height);
        if self.virtual_width > self.width || self.virtual_height > self.height {
            self.x_offset = self
                .x_offset
                .min(self.virtual_width.saturating_sub(self.width));
            self.y_offset = self
                .y_offset
                .min(self.virtual_height.saturating_sub(self.height));
        }
        self.pitch = self.natural_pitch();
    }
}

/// The framebuffer in a snapshot.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SavedFramebuffer {
    config: Config,
    base: Option<u32>,
    blank: bool,
    palette: Vec<u32>,
}

/// The framebuffer of one display.
pub struct Framebuffer {
    memory: GuestMemory,
    /// The bits of a bus address that name RAM.
    bus_mask: u32,
    /// The alias that an address in an answer carries.
    bus_alias: u32,
    /// Base and size of the VideoCore's part of RAM, where a buffer that
    /// the guest did not give is placed.
    gpu_mem: (u32, u32),
    first: (u32, u32),
    config: Config,
    /// The bus address of the buffer, while one is allocated.
    base: Option<u32>,
    blank: bool,
    palette: [u32; 256],
    /// Counts the modes that the scan-out showed: a new mode is a new
    /// surface of the frame protocol.
    generation: u64,
    cached: Option<Frame>,
    /// A buffer outside RAM is logged once.
    warned: bool,
}

/// The words of a value buffer as little-endian bytes.
fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|word| word.to_le_bytes()).collect()
}

impl Framebuffer {
    /// `first` is the size of the first mode (RD7: `config.txt`, else the
    /// machine's, else [`DEFAULT_SIZE`]).
    pub fn new(
        memory: GuestMemory,
        bus_mask: u32,
        bus_alias: u32,
        gpu_mem: (u32, u32),
        first: (u32, u32),
    ) -> Self {
        Self {
            memory,
            bus_mask,
            bus_alias,
            gpu_mem,
            first,
            config: Config::new(first),
            base: None,
            blank: false,
            palette: [0; 256],
            generation: 0,
            cached: None,
            warned: false,
        }
    }

    pub fn reset(&mut self) {
        self.config = Config::new(self.first);
        self.base = None;
        self.blank = false;
        self.palette = [0; 256];
        self.generation = self.generation.wrapping_add(1);
        self.cached = None;
        self.warned = false;
    }

    pub fn config(&self) -> Config {
        self.config
    }

    /// What a snapshot keeps of the framebuffer (RG7, card RC7): the mode,
    /// the buffer, the blank and the palette. The first size and where the
    /// VideoCore's memory is are the machine's.
    pub fn save(&self) -> SavedFramebuffer {
        SavedFramebuffer {
            config: self.config,
            base: self.base,
            blank: self.blank,
            palette: self.palette.to_vec(),
        }
    }

    /// Put back what [`Framebuffer::save`] kept. The scan-out starts a new
    /// surface: what it showed last is of another time.
    pub fn restore(&mut self, saved: SavedFramebuffer) -> Result<(), String> {
        if !saved.config.valid() {
            return Err("the framebuffer's mode is outside what the tags set".into());
        }
        let palette: [u32; 256] = saved
            .palette
            .try_into()
            .map_err(|_| "the framebuffer's palette has no 256 entries".to_string())?;
        self.config = saved.config;
        self.base = saved.base;
        self.blank = saved.blank;
        self.palette = palette;
        self.generation = self.generation.wrapping_add(1);
        self.cached = None;
        self.warned = false;
        Ok(())
    }

    /// The bus address of the buffer, while one is allocated.
    pub fn base(&self) -> Option<u32> {
        self.base
    }

    /// Whether the scan-out has a buffer to show.
    pub fn scanout_active(&self) -> bool {
        self.base.is_some()
    }

    /// Counts the modes that the scan-out showed.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// A change of the mode while a buffer is shown is a new surface.
    fn set(&mut self, config: Config) {
        if config != self.config {
            self.config = config;
            self.generation = self.generation.wrapping_add(1);
        }
    }

    fn allocate(&mut self, base: u32, size: u32) -> (u32, u32) {
        let needed = self.config.size();
        let answer = if size != 0 {
            // The guest gives the buffer: it is used as it is.
            (base, size)
        } else if needed <= self.gpu_mem.1 {
            ((self.gpu_mem.0 & self.bus_mask) | self.bus_alias, needed)
        } else {
            // Larger than the VideoCore's memory: no buffer.
            return (0, 0);
        };
        if self.base != Some(answer.0) {
            self.generation = self.generation.wrapping_add(1);
        }
        self.base = Some(answer.0);
        answer
    }

    /// The response to a framebuffer tag, or `None` when it is not one.
    /// `request` is the value buffer as the guest wrote it.
    pub fn answer(&mut self, tag: u32, request: &[u8]) -> Option<Vec<u8>> {
        let word = |index: usize| {
            request
                .get(index * 4..index * 4 + 4)
                .map_or(0, |bytes| u32::from_le_bytes(bytes.try_into().unwrap()))
        };
        let (first, second) = (word(0), word(1));
        let mut config = self.config;
        Some(match tag {
            0x0004_0001 => {
                let (base, size) = self.allocate(first, second);
                words(&[base, size])
            }
            0x0004_8001 => {
                if self.base.take().is_some() {
                    self.generation = self.generation.wrapping_add(1);
                }
                Vec::new()
            }
            0x0004_0002 => {
                self.blank = first & 1 != 0;
                words(&[first & 1])
            }
            // The physical size: get, test, set.
            0x0004_0003 => words(&[config.width, config.height]),
            0x0004_4003 | 0x0004_8003 => {
                config.width = first;
                config.height = second;
                config.clip();
                if tag == 0x0004_8003 {
                    self.set(config);
                }
                words(&[config.width, config.height])
            }
            // The virtual size.
            0x0004_0004 => words(&[config.virtual_width, config.virtual_height]),
            0x0004_4004 | 0x0004_8004 => {
                config.virtual_width = first;
                config.virtual_height = second;
                config.clip();
                if tag == 0x0004_8004 {
                    self.set(config);
                }
                words(&[config.virtual_width, config.virtual_height])
            }
            // The depth: 8 (with the palette), 16, 24 or 32. Another depth
            // is not taken, and the answer is the depth that stays.
            0x0004_0005 => words(&[config.depth]),
            0x0004_4005 | 0x0004_8005 => {
                if matches!(first, 8 | 16 | 24 | 32) {
                    config.depth = first;
                    config.clip();
                }
                if tag == 0x0004_8005 {
                    self.set(config);
                }
                words(&[config.depth])
            }
            0x0004_0006 => words(&[config.pixel_order]),
            0x0004_4006 | 0x0004_8006 => {
                config.pixel_order = first;
                if tag == 0x0004_8006 {
                    self.set(config);
                }
                words(&[config.pixel_order])
            }
            0x0004_0007 => words(&[config.alpha_mode]),
            0x0004_4007 | 0x0004_8007 => {
                config.alpha_mode = first;
                if tag == 0x0004_8007 {
                    self.set(config);
                }
                words(&[config.alpha_mode])
            }
            0x0004_0008 => words(&[config.pitch]),
            // The pitch of a buffer that the guest allocated: a pitch too
            // short for a row, or longer than a row of the widest mode, is
            // not taken.
            0x0004_8008 => {
                if (config.natural_pitch()..=MAX_PITCH).contains(&first) {
                    config.pitch = first;
                    self.set(config);
                }
                words(&[config.pitch])
            }
            0x0004_0009 => words(&[config.x_offset, config.y_offset]),
            0x0004_4009 | 0x0004_8009 => {
                config.x_offset = first;
                config.y_offset = second;
                config.clip();
                if tag == 0x0004_8009 {
                    self.set(config);
                }
                words(&[config.x_offset, config.y_offset])
            }
            // Overscan: none, whatever is asked.
            0x0004_000a | 0x0004_400a | 0x0004_800a => words(&[0; 4]),
            0x0004_000b => words(&self.palette),
            // The palette: an offset, a count, the entries. The first word
            // of the answer is 0 when they are valid.
            0x0004_400b | 0x0004_800b => {
                let (offset, count) = (first, second);
                if offset > 255 || count == 0 || count > 256 || offset + count > 256 {
                    words(&[1])
                } else {
                    if tag == 0x0004_800b {
                        for index in 0..count {
                            self.palette[(offset + index) as usize] = word(2 + index as usize);
                        }
                        self.cached = None;
                    }
                    words(&[0])
                }
            }
            // One display.
            0x0004_0013 => words(&[1]),
            // The settings of a display, as `bcm2708_fb` reads them: its
            // number, the sizes, the depth, the pitch, the offset, and the
            // bus address of its buffer as a 64-bit word at byte 40.
            0x0004_0014 => {
                let base = self.base.unwrap_or(0);
                words(&[
                    first,
                    config.width,
                    config.height,
                    config.depth,
                    config.pitch,
                    config.virtual_width,
                    config.virtual_height,
                    config.x_offset,
                    config.y_offset,
                    0,
                    base,
                    0,
                ])
            }
            // The display that the next tags act on: only display 0.
            0x0004_8013 => words(&[first]),
            // Wait for the vertical sync: the scan-out has none to wait on.
            0x0004_800e => words(&[0]),
            _ => return None,
        })
    }

    /// The colour of one pixel of `bytes` as blue, green, red, zero.
    fn pixel(&self, bytes: &[u8]) -> [u8; 4] {
        let (mut red, green, mut blue) = match self.config.depth {
            8 => {
                let entry = self.palette[bytes[0] as usize];
                (entry as u8, (entry >> 8) as u8, (entry >> 16) as u8)
            }
            16 => {
                let value = u16::from_le_bytes([bytes[0], bytes[1]]);
                let expand = |value: u16, bits: u32| {
                    let value = value as u32;
                    ((value << (8 - bits)) | (value >> (2 * bits - 8))) as u8
                };
                (
                    expand(value >> 11, 5),
                    expand((value >> 5) & 0x3f, 6),
                    expand(value & 0x1f, 5),
                )
            }
            _ => (bytes[0], bytes[1], bytes[2]),
        };
        if self.config.pixel_order != RGB && self.config.depth != 8 {
            std::mem::swap(&mut red, &mut blue);
        }
        [blue, green, red, 0]
    }

    /// The visible part of the buffer as XRGB8888, with the tiles that
    /// changed since the last frame as its damage.
    pub fn frame(&mut self) -> Frame {
        let config = self.config;
        let mode = Mode {
            width: config.width,
            height: config.height,
            stride: config.width * 4,
            format: PixelFormat::Xrgb8888,
        };
        let mut pixels = vec![0u8; mode.stride as usize * mode.height as usize];
        if let Some(base) = self.base.filter(|_| !self.blank) {
            let step = (config.depth / 8) as usize;
            let rows = config.height as usize;
            let start = u64::from(base & self.bus_mask)
                + u64::from(config.y_offset) * u64::from(config.pitch)
                + u64::from(config.x_offset) * step as u64;
            let span =
                rows.saturating_sub(1) * config.pitch as usize + config.width as usize * step;
            let mut source = vec![0u8; span];
            match self.memory.read_slice(&mut source, GuestAddress(start)) {
                Ok(()) => {
                    for y in 0..rows {
                        let row = &source[y * config.pitch as usize..];
                        let out = &mut pixels[y * mode.stride as usize..];
                        for x in 0..config.width as usize {
                            out[x * 4..x * 4 + 4]
                                .copy_from_slice(&self.pixel(&row[x * step..x * step + step]));
                        }
                    }
                }
                Err(error) => {
                    if !self.warned {
                        self.warned = true;
                        log::warn!(
                            "raspi framebuffer: the buffer at {start:#x} ({span} bytes) is \
                             not in RAM: {error}"
                        );
                    }
                }
            }
        }
        let frame = Frame::compare(mode, pixels, self.cached.as_ref(), TILE);
        self.cached = Some(frame.clone());
        frame
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RAM: u64 = 0x3c00_0000;
    const GPU_MEM: (u32, u32) = (0x3c00_0000, 0x0400_0000);

    fn framebuffer() -> Framebuffer {
        let memory = GuestMemory::from_ranges(&[(GuestAddress(RAM), 0x0400_0000)]).unwrap();
        Framebuffer::new(memory, 0x3fff_ffff, 0xc000_0000, GPU_MEM, DEFAULT_SIZE)
    }

    fn read(bytes: &[u8], word: usize) -> u32 {
        u32::from_le_bytes(bytes[word * 4..word * 4 + 4].try_into().unwrap())
    }

    #[test]
    fn a_snapshot_keeps_the_mode_the_buffer_and_the_palette_and_refuses_a_bad_mode() {
        let mut fb = framebuffer();
        fb.answer(0x0004_8003, &words(&[640, 480])).unwrap();
        fb.answer(0x0004_8005, &words(&[8])).unwrap();
        fb.answer(0x0004_800b, &words(&[3, 2, 0x11, 0x22])).unwrap();
        fb.answer(0x0004_0001, &words(&[16, 0])).unwrap();
        let saved = fb.save();
        let bytes = serde_json::to_vec(&saved).unwrap();
        let mut other = framebuffer();
        let generation = other.generation();
        other
            .restore(serde_json::from_slice(&bytes).unwrap())
            .unwrap();
        assert_eq!(other.config(), fb.config());
        assert_eq!(other.base(), fb.base());
        assert_eq!(other.save(), saved);
        assert_ne!(other.generation(), generation, "a new surface");
        // A mode the tags cannot set, and a short palette, are refused.
        for bad in [
            SavedFramebuffer {
                config: Config {
                    pitch: MAX_PITCH + 4,
                    ..saved.config
                },
                ..saved.clone()
            },
            SavedFramebuffer {
                config: Config {
                    width: MAX_SIZE.0 + 1,
                    ..saved.config
                },
                ..saved.clone()
            },
            SavedFramebuffer {
                config: Config {
                    depth: 12,
                    ..saved.config
                },
                ..saved.clone()
            },
            SavedFramebuffer {
                palette: vec![0; 3],
                ..saved.clone()
            },
        ] {
            assert!(other.restore(bad).is_err());
        }
        assert_eq!(other.save(), saved, "a refused state changes nothing");
    }

    #[test]
    fn the_first_mode_is_1024_by_768_in_16_bits_with_no_buffer() {
        let mut fb = framebuffer();
        let size = fb.answer(0x0004_0003, &[]).unwrap();
        assert_eq!((read(&size, 0), read(&size, 1)), (1024, 768));
        assert_eq!(read(&fb.answer(0x0004_0005, &[]).unwrap(), 0), 16);
        assert_eq!(read(&fb.answer(0x0004_0008, &[]).unwrap(), 0), 2048);
        assert_eq!(read(&fb.answer(0x0004_0013, &[]).unwrap(), 0), 1);
        assert!(!fb.scanout_active());
        let settings = fb.answer(0x0004_0014, &words(&[0])).unwrap();
        assert_eq!(settings.len(), 48);
        assert_eq!(
            (read(&settings, 1), read(&settings, 2), read(&settings, 3)),
            (1024, 768, 16)
        );
    }

    #[test]
    fn a_buffer_the_guest_does_not_give_is_in_gpu_mem_with_the_bus_alias() {
        let mut fb = framebuffer();
        let answer = fb.answer(0x0004_0001, &words(&[16, 0])).unwrap();
        assert_eq!(read(&answer, 0), 0xfc00_0000);
        assert_eq!(read(&answer, 1), 2048 * 768);
        assert!(fb.scanout_active());
        // A mode larger than gpu_mem gets no buffer.
        fb.gpu_mem.1 = 0x0200_0000;
        fb.answer(0x0004_8003, &words(&[4096, 4096])).unwrap();
        fb.answer(0x0004_8004, &words(&[4096, 4096])).unwrap();
        fb.answer(0x0004_8005, &words(&[32])).unwrap();
        let answer = fb.answer(0x0004_0001, &words(&[16, 0])).unwrap();
        assert_eq!((read(&answer, 0), read(&answer, 1)), (0, 0));
    }

    #[test]
    fn a_buffer_and_a_pitch_that_the_guest_gives_are_taken() {
        let mut fb = framebuffer();
        let base = 0xc000_0000 | RAM as u32 | 0x10_0000;
        let answer = fb.answer(0x0004_0001, &words(&[base, 4096 * 768])).unwrap();
        assert_eq!((read(&answer, 0), read(&answer, 1)), (base, 4096 * 768));
        assert_eq!(
            read(&fb.answer(0x0004_8008, &words(&[4096])).unwrap(), 0),
            4096
        );
        // Too short for a row: the pitch stays.
        assert_eq!(
            read(&fb.answer(0x0004_8008, &words(&[100])).unwrap(), 0),
            4096
        );
    }

    #[test]
    fn a_pitch_past_a_row_of_the_widest_mode_is_not_taken() {
        let mut fb = framebuffer();
        for pitch in [u32::MAX, MAX_PITCH + 4] {
            assert_eq!(
                read(&fb.answer(0x0004_8008, &words(&[pitch])).unwrap(), 0),
                2048
            );
        }
        assert_eq!(
            read(&fb.answer(0x0004_8008, &words(&[MAX_PITCH])).unwrap(), 0),
            MAX_PITCH
        );
        // The largest pitch with the largest height still fits in a u32 and
        // in no more than 64 MiB, and the scan-out reads it.
        fb.answer(0x0004_8003, &words(&[4096, 4096])).unwrap();
        fb.answer(0x0004_8004, &words(&[4096, 4096])).unwrap();
        fb.answer(0x0004_8005, &words(&[32])).unwrap();
        fb.answer(0x0004_8008, &words(&[MAX_PITCH])).unwrap();
        assert_eq!(fb.config().size(), 64 << 20);
        let answer = fb.answer(0x0004_0001, &words(&[16, 0])).unwrap();
        assert_eq!(
            (read(&answer, 0), read(&answer, 1)),
            (0xfc00_0000, 64 << 20)
        );
        assert_eq!(fb.frame().mode.width, 4096);
    }

    #[test]
    fn a_mode_is_clipped_and_a_size_of_zero_is_the_small_size() {
        let mut fb = framebuffer();
        let answer = fb.answer(0x0004_8003, &words(&[9000, 0])).unwrap();
        assert_eq!((read(&answer, 0), read(&answer, 1)), (4096, 488));
        // A test tag answers without setting.
        let answer = fb.answer(0x0004_4003, &words(&[800, 600])).unwrap();
        assert_eq!((read(&answer, 0), read(&answer, 1)), (800, 600));
        let answer = fb.answer(0x0004_0003, &[]).unwrap();
        assert_eq!((read(&answer, 0), read(&answer, 1)), (4096, 488));
        // An unknown depth is not taken.
        assert_eq!(read(&fb.answer(0x0004_8005, &words(&[12])).unwrap(), 0), 16);
        // The offset stays inside the virtual size.
        fb.answer(0x0004_8003, &words(&[640, 480])).unwrap();
        fb.answer(0x0004_8004, &words(&[640, 960])).unwrap();
        let answer = fb.answer(0x0004_8009, &words(&[10, 1000])).unwrap();
        assert_eq!((read(&answer, 0), read(&answer, 1)), (0, 480));
    }

    #[test]
    fn the_scanout_turns_each_depth_into_xrgb() {
        let mut fb = framebuffer();
        fb.answer(0x0004_8003, &words(&[2, 1])).unwrap();
        fb.answer(0x0004_8004, &words(&[2, 1])).unwrap();
        for (depth, order, bytes, expected) in [
            // 32 bits, RGB: red in the low byte.
            (32, 1, vec![0xff, 0x80, 0x01, 0x00], [0x01, 0x80, 0xff, 0]),
            (32, 0, vec![0xff, 0x80, 0x01, 0x00], [0xff, 0x80, 0x01, 0]),
            (24, 1, vec![0x10, 0x20, 0x30], [0x30, 0x20, 0x10, 0]),
            // 16 bits: RGB565, red on top.
            (16, 1, vec![0x00, 0xf8], [0, 0, 0xff, 0]),
            (16, 1, vec![0xe0, 0x07], [0, 0xff, 0, 0]),
            (16, 0, vec![0x00, 0xf8], [0xff, 0, 0, 0]),
        ] {
            fb.answer(0x0004_8005, &words(&[depth])).unwrap();
            fb.answer(0x0004_8006, &words(&[order])).unwrap();
            let base = fb.answer(0x0004_0001, &words(&[16, 0])).unwrap();
            let at = u64::from(read(&base, 0) & 0x3fff_ffff);
            let mut row = bytes.clone();
            row.extend(&bytes);
            fb.memory.write_slice(&row, GuestAddress(at)).unwrap();
            let frame = fb.frame();
            assert_eq!(frame.mode.width, 2);
            assert_eq!(&frame.pixels[..4], &expected, "{depth} bits, order {order}");
            assert_eq!(&frame.pixels[4..8], &expected);
        }
        // 8 bits through the palette: red, green and blue in the low bytes.
        fb.answer(0x0004_8005, &words(&[8])).unwrap();
        fb.answer(0x0004_800b, &words(&[5, 1, 0x0030_2010]))
            .unwrap();
        let base = fb.answer(0x0004_0001, &words(&[16, 0])).unwrap();
        let at = u64::from(read(&base, 0) & 0x3fff_ffff);
        fb.memory.write_slice(&[5, 5], GuestAddress(at)).unwrap();
        assert_eq!(&fb.frame().pixels[..4], &[0x30, 0x20, 0x10, 0]);
        assert_eq!(
            read(&fb.answer(0x0004_800b, &words(&[255, 2])).unwrap(), 0),
            1
        );
    }

    #[test]
    fn only_changed_tiles_are_damage_and_a_mode_change_is_a_new_surface() {
        let mut fb = framebuffer();
        fb.answer(0x0004_8005, &words(&[32])).unwrap();
        let base = fb.answer(0x0004_0001, &words(&[16, 0])).unwrap();
        let at = u64::from(read(&base, 0) & 0x3fff_ffff);
        let generation = fb.generation();
        let first = fb.frame();
        assert_eq!(first.damage.len(), 1);
        assert_eq!((first.mode.width, first.mode.height), (1024, 768));
        assert!(fb.frame().damage.is_empty());
        // One pixel at (40, 20) is one tile.
        fb.memory
            .write_slice(&[1, 2, 3, 0], GuestAddress(at + 20 * 4096 + 40 * 4))
            .unwrap();
        let frame = fb.frame();
        assert_eq!(frame.damage.len(), 1);
        assert_eq!(
            (frame.damage[0].x, frame.damage[0].y, frame.damage[0].width),
            (32, 16, 16)
        );
        fb.answer(0x0004_8003, &words(&[800, 600])).unwrap();
        fb.answer(0x0004_8004, &words(&[800, 600])).unwrap();
        assert_ne!(fb.generation(), generation);
        let frame = fb.frame();
        assert_eq!((frame.mode.width, frame.mode.height), (800, 600));
        assert_eq!(frame.damage.len(), 1);
        // A release stops the scan-out, a reset forgets the mode.
        fb.answer(0x0004_8001, &[]).unwrap();
        assert!(!fb.scanout_active());
        fb.reset();
        let size = fb.answer(0x0004_0003, &[]).unwrap();
        assert_eq!((read(&size, 0), read(&size, 1)), (1024, 768));
    }
}
