//! The write-back of a render target to guest RAM at the sizes of a
//! desktop (card #2989): what it costs, and that the bytes in guest RAM are
//! those of the layout, pixel by pixel. The sizes and the pixel sizes are
//! those of the passes that the renderer's own time log gave: they are
//! structural numbers and come from no file of a guest.

use std::fs::File;
use std::os::fd::FromRawFd;

use vm_memory::{Bytes, FileOffset, GuestAddress};

use super::render_tests::{node, open};
use super::target::{Format, Layout, Target};
use super::uat::{PAGE, UserVm};
use super::vulkan::{Reads, VulkanRenderer, allocate_or_fall_back, host_type};
use crate::GuestMemory;

const RAM: u64 = 0x8_0000_0000;
const RAM_BYTES: usize = 64 << 20;
pub(super) const TTBS: u64 = RAM;
const TOP: u64 = RAM + PAGE;
const MIDDLE: u64 = RAM + 2 * PAGE;
const LEAF: u64 = RAM + 3 * PAGE;
pub(super) const SLOT: u32 = 1;
/// The VAs of the targets, and the RAM behind them: the pages of one half
/// of the RAM in reverse order, so that no two of them are adjacent.
pub(super) const VA: u64 = 0x1_0000_0000;
const BACKING: u64 = RAM + (32 << 20);
const PAGES: u64 = (32 << 20) / PAGE;

pub(super) fn phys(va: u64) -> u64 {
    BACKING + (PAGES - 1 - (va - VA) / PAGE) * PAGE + va % PAGE
}

/// Guest RAM from a memfd, as the apple machine's, with one user context
/// that maps [`PAGES`] pages at [`VA`].
pub(super) fn guest() -> (GuestMemory, UserVm) {
    // SAFETY: memfd_create with a NUL-terminated name; the fd is owned by
    // the File from here.
    let file = unsafe {
        let fd = libc::memfd_create(
            c"agx-write-back".as_ptr(),
            libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
        );
        assert!(fd >= 0, "memfd_create: {}", std::io::Error::last_os_error());
        File::from_raw_fd(fd)
    };
    file.set_len(RAM_BYTES as u64).unwrap();
    let memory = GuestMemory::from_ranges_with_files([(
        GuestAddress(RAM),
        RAM_BYTES,
        Some(FileOffset::new(file, 0)),
    )])
    .unwrap();
    let entry = |at: u64, value: u64| memory.write_obj(value, GuestAddress(at)).unwrap();
    let index = |level: u32| (VA >> (14 + 11 * level)) & 0x7ff;
    entry(
        TTBS + u64::from(SLOT) * 16,
        TOP | 1 | (u64::from(SLOT) << 48),
    );
    entry(TOP + index(2) * 8, MIDDLE | 3);
    entry(MIDDLE + index(1) * 8, LEAF | 3);
    for n in 0..PAGES {
        entry(LEAF + (index(0) + n) * 8, phys(VA + n * PAGE) | 3);
    }
    let users = UserVm::new(memory.clone(), TTBS);
    (memory, users)
}

/// A pattern that no two neighbouring texels share.
fn pattern(len: usize) -> Vec<u8> {
    (0..len)
        .map(|n| ((n as u32).wrapping_mul(0x9e37_79b1) >> 23) as u8)
        .collect()
}

fn pages(len: usize) -> impl Iterator<Item = (u64, std::ops::Range<usize>)> {
    (0..len)
        .step_by(PAGE as usize)
        .map(move |at| (phys(VA + at as u64), at..len.min(at + PAGE as usize)))
}

pub(super) fn write(memory: &GuestMemory, bytes: &[u8]) {
    for (pa, part) in pages(bytes.len()) {
        memory.write_slice(&bytes[part], GuestAddress(pa)).unwrap();
    }
}

pub(super) fn read(memory: &GuestMemory, len: usize) -> Vec<u8> {
    let mut out = vec![0u8; len];
    for (pa, part) in pages(len) {
        memory.read_slice(&mut out[part], GuestAddress(pa)).unwrap();
    }
    out
}

/// The targets of the measured passes, by what they are.
pub(super) fn measured() -> Vec<(&'static str, Target)> {
    let tiled =
        |format, width, height| Target::plain(0, format, Layout::GpuTiled, width, height, VA);
    let mut compressed = tiled(Format::Bgra8Unorm, 1920, 1080);
    // Behind the texels, in a page of its own.
    compressed.view.meta = Some(VA + compressed.span() as u64);
    // The two planes of G162, the second behind the rows of the first.
    let mut planes = tiled(Format::Bgr10A8Planes, 1920, 1080);
    planes.view.alpha_plane = Some(VA + 1920 * 4 * 1088);
    let strip = Layout::Linear { stride: 7680 };
    vec![
        (
            "linear strip",
            Target::plain(0, Format::Bgra8Unorm, strip, 1920, 24, VA),
        ),
        ("tiled", tiled(Format::Bgra8Unorm, 1920, 1080)),
        ("tiled, compressed", compressed),
        ("two planes", planes),
        ("tiled, 8 bytes", tiled(Format::Rgba16Float, 1920, 1080)),
        ("tiled", tiled(Format::Bgra8Unorm, 2056, 1216)),
        ("tiled, small", tiled(Format::Bgra8Unorm, 242, 137)),
    ]
}

/// A render pass that draws nothing leaves the bytes of each target of a
/// desktop's sizes as they were, texels and padding, whatever memory of the
/// host the pass goes through. With `--nocapture` it prints what each render
/// and its write-back took.
#[test]
fn a_target_of_a_desktops_size_is_written_back_with_the_same_bytes() {
    let (memory, mut users) = guest();
    let mut renderer = VulkanRenderer::new(memory.clone(), node());
    if open(&mut renderer).is_none() {
        return;
    }
    for (what, target) in measured() {
        // To the end of the texels, of the second plane where there is one.
        let last = target.planes().pop().unwrap();
        let texels = (last.address - VA) as usize + last.span();
        let len = texels + target.meta_bytes();
        let mut before = pattern(len);
        if let Some(alpha) = target.view.alpha_plane {
            // A word of the first plane has 30 bits of colour.
            let words = &mut before[..(alpha - VA) as usize];
            words.iter_mut().skip(3).step_by(4).for_each(|b| *b &= 0x3f);
        }
        if target.format == Format::Rgba16Float {
            // No half is a NaN, whose bits a host may change.
            before
                .iter_mut()
                .skip(1)
                .step_by(2)
                .for_each(|b| *b &= 0xbf);
        }
        // The metadata of a fresh image: every tile holds its texels.
        before[texels..].fill(0);
        let mut times = Vec::new();
        for _ in 0..3 {
            write(&memory, &before);
            users.begin_job(SLOT).unwrap();
            times.push(renderer.preserve(&mut users, SLOT, &[target]).unwrap());
            let after = read(&memory, len);
            assert!(
                after[..texels] == before[..texels],
                "{what}: the bytes changed"
            );
        }
        let (render, write_back) = times.iter().min_by_key(|t| t.1).unwrap();
        eprintln!(
            "{what} {}x{}: render {:.2} ms, of it write-back {:.2} ms",
            target.width,
            target.height,
            render.as_secs_f64() * 1e3,
            write_back.as_secs_f64() * 1e3
        );
    }
}

/// The CPU reads what the device wrote from memory that it caches, where
/// the device has a type that is host-visible, coherent and cached (card
/// #2989), and else from the first host-visible type, as each other mapped
/// buffer takes. The first list has the order that RADV gives: the cached
/// type is the last.
#[test]
fn a_buffer_that_the_cpu_reads_back_is_in_cached_memory() {
    use ash::vk::MemoryPropertyFlags as M;
    let mapped = M::HOST_VISIBLE | M::HOST_COHERENT;
    let cached = mapped | M::HOST_CACHED;
    let types = [M::DEVICE_LOCAL, mapped, M::DEVICE_LOCAL | mapped, cached];
    assert_eq!(host_type(&types, 0b1111, Reads::Cpu), Some(3));
    assert_eq!(host_type(&types, 0b1111, Reads::Device), Some(1));
    // What shaders read is in the card's memory, if the CPU can write there.
    assert_eq!(host_type(&types, 0b1111, Reads::Shaders), Some(2));
    assert_eq!(host_type(&types, 0b1011, Reads::Shaders), Some(1));
    // The buffer cannot take the cached type, or there is none.
    assert_eq!(host_type(&types, 0b0111, Reads::Cpu), Some(1));
    assert_eq!(host_type(&types[..3], 0b1111, Reads::Cpu), Some(1));
    // A cached type that is not coherent needs flushes that no one makes.
    let types = [mapped, M::HOST_VISIBLE | M::HOST_CACHED];
    assert_eq!(host_type(&types, 0b11, Reads::Cpu), Some(0));
    assert_eq!(host_type(&[M::DEVICE_LOCAL], 1, Reads::Cpu), None);
}

/// What is asked for, in order, when the card's memory is full: the same
/// memory again after the spares are dropped, and then the host's memory for
/// what shaders read, whether there were spares or not. The other readers have
/// no second kind of memory.
#[test]
fn a_buffer_of_shaders_falls_back_to_the_hosts_memory_after_the_spares() {
    use Reads::{Cpu, Device, Shaders};
    // `refused` of the calls fail, one after the other.
    let ask = |reads, spares: bool, refused: usize| {
        let mut asked = Vec::new();
        let made = allocate_or_fall_back(
            reads,
            |reads| {
                asked.push(reads);
                match asked.len() > refused {
                    true => Ok(reads),
                    false => Err(format!("refusal {}", asked.len())),
                }
            },
            || spares,
        );
        (made.ok(), asked)
    };
    for spares in [false, true] {
        for reads in [Device, Cpu, Shaders] {
            assert_eq!(ask(reads, spares, 0), (Some(reads), vec![reads]));
        }
    }
    let again = vec![Shaders, Shaders];
    assert_eq!(ask(Shaders, true, 1), (Some(Shaders), again));
    let all = vec![Shaders, Shaders, Device];
    assert_eq!(ask(Shaders, true, 2), (Some(Device), all.clone()));
    assert_eq!(ask(Shaders, true, 3), (None, all));
    let no_spares = vec![Shaders, Device];
    assert_eq!(ask(Shaders, false, 1), (Some(Device), no_spares));
    for reads in [Device, Cpu] {
        assert_eq!(ask(reads, true, 2), (None, vec![reads, reads]));
        assert_eq!(ask(reads, false, 1), (None, vec![reads]));
    }
}
