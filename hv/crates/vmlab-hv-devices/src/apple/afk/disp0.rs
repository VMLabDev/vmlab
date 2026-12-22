//! `disp0-service`, the display interface that m1n1 speaks to the DCP on
//! endpoint `0x23` before Linux comes (phase asahi, card Z29, I12 of
//! `DESIGN.md`): an EPIC service on AFK, whose commands find the display,
//! give its timing and colour modes, set a mode and put m1n1's framebuffer
//! on it.
//!
//! Sources: W2, m1n1 v1.9.9, `src/dcp_iboot.c` and `dcp_iboot.h` (the
//! endpoint, the service matched by its name, the command of sub type
//! `0xc0` with a buffer of the AP's each way, the header of the request
//! and of the answer, the operations and their numbers, the layouts of a
//! timing mode, a colour mode, a layer, a rectangle and the answers),
//! `src/display.c` (`display_configure`: which commands come in which
//! order, how m1n1 picks its modes and sizes its framebuffer, and that
//! it waits a fixed time for a swap and no completion), `src/afk.c`
//! (`afk_epic_start_interface`, `afk_epic_command`) and `src/fb.c` (the
//! pixel of 30 bits that it draws). Read for facts under D3, nothing
//! copied. Where m1n1 does not say what the firmware answers, the choice
//! below is ours (mark D).
//!
//! The request in the AP's transmit buffer: the operation, the length of
//! the request with its header of 16 bytes, two words m1n1 leaves at
//! zero, then the operation's input. The answer in the AP's receive
//! buffer: the operation, the length of the answer with its header of 8
//! bytes, then the output. The DCP's display is the one of IOMFB
//! (`iomfb.rs`): the same modes, the same mode, the same scene, so that
//! what m1n1 sets is on the display when Linux's driver comes, and its
//! first swap replaces it (I13).

use crate::apple::iomfb::scanout::{FORMAT_BGRA, FORMAT_L10R, FORMAT_RGBA, Layer, Rect, SURFACES};
use crate::apple::iomfb::{Iomfb, MODES, Mode};

/// The endpoint of the interface.
pub const ENDPOINT: u8 = 0x23;
/// The name the service is announced and matched by.
pub const NAME: &str = "disp0-service";

/// The operations (`enum IBootCmd`).
pub const SET_SURFACE: u32 = 1;
pub const SET_POWER: u32 = 2;
pub const GET_HPD: u32 = 3;
pub const GET_TIMING_MODES: u32 = 4;
pub const GET_COLOR_MODES: u32 = 5;
pub const SET_MODE: u32 = 6;
pub const SWAP_BEGIN: u32 = 15;
pub const SWAP_SET_LAYER: u32 = 16;
pub const SWAP_END: u32 = 18;

/// The header of a request and of an answer.
pub const REQUEST_HEADER: usize = 16;
pub const ANSWER_HEADER: usize = 8;

/// `dcp_timing_mode_t` and `dcp_color_mode_t`: 24 bytes each.
pub const MODE_SIZE: usize = 24;
/// `dcp_layer_t`, packed: three planes of 44 bytes, then the plane
/// count, the size, the format, the colour space, the EOTF and the
/// transform.
pub const LAYER_SIZE: usize = 164;
const PLANE_ADDR: usize = 4;
const PLANE_STRIDE: usize = 16;
const LAYER_WIDTH: usize = 140;
const LAYER_HEIGHT: usize = 144;
const LAYER_FORMAT: usize = 148;
/// `swap_set_layer_cmd` before 13.3 and from 13.3: the layer number, the
/// layer, and the two rectangles, which 13.3 puts 8 bytes later.
pub const SET_LAYER_V12_3: usize = 8 + LAYER_SIZE + 2 * 16 + 4;
pub const SET_LAYER_V13_3: usize = SET_LAYER_V12_3 + 8;

/// The surface formats of the interface (`enum DCPSurfaceFmt`) that the
/// display shows: bytes blue, green, red, alpha; red, green, blue,
/// alpha; and `w30r`, m1n1's pixel of 10 bits of each colour in a 32-bit
/// word, red highest.
pub const FMT_BGRA: u32 = 1;
pub const FMT_RGBA: u32 = 3;
pub const FMT_W30R: u32 = 9;

/// The one colour mode of the display (mark D): valid, BT.601/709, SDR
/// gamma, RGB, 24 bits a pixel, the RGB of 8 bits of IOMFB's colour mode
/// and of the EDID. With 3 bytes a pixel m1n1 finds the boot stage's
/// framebuffer large enough for the mode it picks, and swaps in place.
pub const COLOR_MODE: [u32; 5] = [1, 1, 1, 1, 24];

/// The return code of what the service does not serve (mark D, as the
/// other services of `afk.rs`).
pub const UNSUPPORTED: u32 = super::UNSUPPORTED;

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

/// The DCP fourcc of the interface's format, `None` for one the display
/// does not show.
pub fn format(fmt: u32) -> Option<u32> {
    match fmt {
        FMT_BGRA => Some(FORMAT_BGRA),
        FMT_RGBA => Some(FORMAT_RGBA),
        FMT_W30R => Some(FORMAT_L10R),
        _ => None,
    }
}

/// The surface of a `dcp_layer_t`, from its first plane, the whole of it
/// on the whole of the display unless rectangles follow. Its pixels have
/// no alpha m1n1 sets (`fb.c`), so it is shown premultiplied, as the
/// formats without alpha of Linux's driver: over the black background
/// each pixel shows its colour.
fn layer(bytes: &[u8], name: &str) -> Option<Layer> {
    let fmt = u32_at(bytes, LAYER_FORMAT);
    let Some(format) = format(fmt) else {
        log::warn!("{name}: a surface of format {fmt} is not shown");
        return None;
    };
    let (width, height) = (u32_at(bytes, LAYER_WIDTH), u32_at(bytes, LAYER_HEIGHT));
    let whole = Rect {
        x: 0,
        y: 0,
        w: width,
        h: height,
    };
    Some(Layer {
        iova: u64_at(bytes, PLANE_ADDR),
        format,
        stride: u32_at(bytes, PLANE_STRIDE),
        width,
        height,
        src: whole,
        dst: whole,
        premultiplied: true,
        address_format: crate::apple::iomfb::scanout::ADDRESS_LINEAR,
        second_plane: 0,
    })
}

/// A `dcp_rect_t`: width, height, then the corner.
fn rect(bytes: &[u8], at: usize) -> Rect {
    Rect {
        w: u32_at(bytes, at),
        h: u32_at(bytes, at + 4),
        x: u32_at(bytes, at + 8),
        y: u32_at(bytes, at + 12),
    }
}

/// The timing mode of `mode`: valid, its size, and its refresh rate in
/// 16.16.
fn timing(mode: &Mode) -> [u8; MODE_SIZE] {
    let mut out = [0; MODE_SIZE];
    for (n, value) in [
        1,
        mode.horizontal.active,
        mode.vertical.active,
        mode.refresh << 16,
    ]
    .into_iter()
    .enumerate()
    {
        out[n * 4..n * 4 + 4].copy_from_slice(&value.to_le_bytes());
    }
    out
}

/// The mode of the display that a timing mode names: its size, and its
/// refresh rate to the nearest Hz.
fn named(bytes: &[u8]) -> Option<&'static Mode> {
    let (width, height, fps) = (u32_at(bytes, 4), u32_at(bytes, 8), u32_at(bytes, 12));
    let refresh = (fps + 0x8000) >> 16;
    MODES.iter().find(|mode| {
        mode.horizontal.active == width && mode.vertical.active == height && mode.refresh == refresh
    })
}

/// One request of m1n1, `tx` as it is in its transmit buffer: the answer
/// for its receive buffer, or the return code of a request the service
/// does not serve.
pub fn serve(iomfb: &mut Iomfb, tx: &[u8], name: &str) -> Result<Vec<u8>, u32> {
    if tx.len() < REQUEST_HEADER {
        log::warn!("{name}: a request of {} bytes", tx.len());
        return Err(UNSUPPORTED);
    }
    let op = u32_at(tx, 0);
    let len = (u32_at(tx, 4) as usize).clamp(REQUEST_HEADER, tx.len());
    let input = &tx[REQUEST_HEADER..len];
    let mut output = Vec::new();
    let modes = iomfb.modes();
    match op {
        // With no display connected (card YC3, mark D) nothing can be
        // set or shown: the power and the three questions stay.
        SET_MODE | SET_SURFACE | SWAP_BEGIN | SWAP_SET_LAYER | SWAP_END if !iomfb.connected() => {
            log::warn!("{name}: operation {op} with no display connected is refused");
            return Err(UNSUPPORTED);
        }
        SET_POWER => {
            // The display has no power state of its own (mark D): the
            // mode and the scene stay.
            let on = input.first().is_some_and(|b| *b != 0);
            log::info!("{name}: power {}", if on { "on" } else { "off" });
        }
        GET_HPD => {
            // Connected, with the modes of IOMFB and one colour mode; or
            // not connected, with no mode of either kind (card YC3).
            let connected = iomfb.connected();
            output.extend_from_slice(&[u8::from(connected), 0, 0, 0]);
            output.extend_from_slice(&(modes.len() as u32).to_le_bytes());
            output.extend_from_slice(&u32::from(connected).to_le_bytes());
        }
        GET_TIMING_MODES => {
            output.extend_from_slice(&(modes.len() as u32).to_le_bytes());
            for mode in modes {
                output.extend_from_slice(&timing(mode));
            }
        }
        GET_COLOR_MODES if !iomfb.connected() => {
            output.extend_from_slice(&0u32.to_le_bytes());
        }
        GET_COLOR_MODES => {
            output.extend_from_slice(&1u32.to_le_bytes());
            for value in COLOR_MODE {
                output.extend_from_slice(&value.to_le_bytes());
            }
            output.extend_from_slice(&[0; 4]);
        }
        SET_MODE if input.len() >= 2 * MODE_SIZE => {
            let Some(mode) = named(&input[..MODE_SIZE]) else {
                log::warn!(
                    "{name}: SET_MODE names no mode of ours: {}x{} at {:#x}",
                    u32_at(input, 4),
                    u32_at(input, 8),
                    u32_at(input, 12)
                );
                return Err(UNSUPPORTED);
            };
            iomfb.set_mode(mode);
        }
        SET_SURFACE if input.len() >= LAYER_SIZE => {
            // The one surface on the display: a scene of the mode with it
            // alone over black.
            let shown = layer(input, name);
            iomfb.show(|scene| {
                scene.background = 0xff00_0000;
                scene.layers = [None; SURFACES];
                scene.layers[0] = shown;
            });
            if let Some(shown) = shown {
                log::info!(
                    "{name}: the surface at bus address {:#x}, {}x{}",
                    shown.iova,
                    shown.width,
                    shown.height
                );
            }
        }
        SWAP_BEGIN => {
            *iomfb.staged() = Some(Vec::new());
            let id = iomfb.next_swap_id();
            output.extend_from_slice(&[0; 12]);
            output.extend_from_slice(&id.to_le_bytes());
            output.extend_from_slice(&[0; 4]);
        }
        SWAP_SET_LAYER if [SET_LAYER_V12_3, SET_LAYER_V13_3].contains(&input.len()) => {
            let id = u32_at(input, 4) as usize;
            let rects = if input.len() == SET_LAYER_V13_3 {
                8 + LAYER_SIZE + 8
            } else {
                8 + LAYER_SIZE
            };
            let Some(staged) = iomfb.staged().as_mut() else {
                log::warn!("{name}: SWAP_SET_LAYER outside a swap");
                return Err(UNSUPPORTED);
            };
            if id >= SURFACES {
                log::warn!("{name}: layer {id} is not one of {SURFACES}");
                return Err(UNSUPPORTED);
            }
            if let Some(mut shown) = layer(&input[8..8 + LAYER_SIZE], name) {
                shown.src = rect(input, rects);
                shown.dst = rect(input, rects + 16);
                staged.retain(|(layer, _)| *layer != id);
                staged.push((id, shown));
            }
        }
        SWAP_END => {
            let Some(staged) = iomfb.staged().take() else {
                log::warn!("{name}: SWAP_END outside a swap");
                return Err(UNSUPPORTED);
            };
            // The layers the swap set; the others stay (mark D).
            iomfb.show(|scene| {
                for (id, shown) in staged {
                    scene.layers[id] = Some(shown);
                }
            });
        }
        _ => {
            log::warn!(
                "{name}: operation {op} with {} bytes is not served",
                input.len()
            );
            return Err(UNSUPPORTED);
        }
    }
    let mut answer = op.to_le_bytes().to_vec();
    answer.extend_from_slice(&((ANSWER_HEADER + output.len()) as u32).to_le_bytes());
    answer.extend_from_slice(&output);
    Ok(answer)
}
