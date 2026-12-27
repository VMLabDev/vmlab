//! Card #3178 (stops G1000 and G1001): the guest takes a surface back while
//! the host reads the display. The surfaces are behind a real `Dart`, whose
//! error register is what the guest's driver panics on, and the guest's side
//! does what the 13.5 kernel does: it unmaps a surface, or draws into it
//! again, as soon as the swap that replaced it has completed.

use std::sync::atomic::{AtomicU64, Ordering};

use vm_memory::{Bytes, GuestAddress};

use super::*;
use crate::GuestMemory;
use crate::apple::bootfb::{BootFramebuffer, Geometry};
use crate::apple::dart::{self, Dart, ERROR_FLAG, PAGE, reg};

/// Guest RAM of the test, the two tables in it and the two surfaces.
const RAM: u64 = 0x8_0000_0000;
const L1: u64 = RAM;
const L2: u64 = RAM + PAGE;
const PICTURES: [u64; 2] = [RAM + 4 * PAGE, RAM + 8 * PAGE];
/// The bus addresses of the surfaces, each of two pages.
const IOVAS: [u64; 2] = [16 * PAGE, 32 * PAGE];
/// A surface: 64 pixels in a row, so that a page has 64 rows.
const WIDTH: u32 = 64;
const HEIGHT: u32 = 128;
/// The colour of every pixel of the first and of the second surface, and
/// of what the guest draws into the first after it has it back.
const COLOURS: [[u8; 4]; 2] = [[0x10, 0x20, 0x30, 0xff], [0x40, 0x50, 0x60, 0xff]];
const REUSED: [u8; 4] = [0x70, 0x80, 0x90, 0xff];

type Hook = Arc<Mutex<Option<Box<dyn FnOnce() + Send>>>>;

struct Guest {
    ram: GuestMemory,
    dart: Arc<Mutex<Dart>>,
    ap: Arc<Mutex<Ap>>,
    display: BootFramebuffer,
    /// Runs once, in the middle of the display's next read of a surface.
    middle: Hook,
}

/// Map the two pages of surface `n`, or take them away.
fn map(ram: &GuestMemory, n: usize, mapped: bool) {
    for page in 0..2 {
        let at = PAGE * page;
        let (_, index) = dart::indices(IOVAS[n] + at);
        let entry = if mapped {
            dart::pte(PICTURES[n] + at)
        } else {
            0
        };
        ram.write_obj(entry.to_le(), GuestAddress(L2 + 8 * index as u64))
            .unwrap();
    }
}

fn draw(ram: &GuestMemory, n: usize, colour: [u8; 4]) {
    let pixels = colour.repeat((WIDTH * HEIGHT) as usize);
    ram.write_slice(&pixels, GuestAddress(PICTURES[n])).unwrap();
}

/// The swap that shows surface `n` in the corner, and its ID.
fn show(ap: &mut Ap, n: usize) -> u32 {
    let mut layers = [None; scanout::SURFACES];
    layers[0] = Some(scanout::Layer {
        iova: IOVAS[n],
        ..layer(scanout::FORMAT_BGRA, WIDTH, HEIGHT, 0, 0)
    });
    swap(
        ap,
        scanout::Swap {
            id: 0,
            mask: 1,
            background: 0,
            layers,
            clear: false,
        },
    )
}

/// The same, while the GPU still draws the surface: the request says that the
/// swap waits for its fence.
fn show_fenced(ap: &mut Ap, n: usize) -> u32 {
    let start = ap.call(
        "A407",
        &[0; scanout::START_SIZE],
        scanout::START_SIZE as u32,
    );
    let id = le32(&start, 0);
    let mut layers = [None; scanout::SURFACES];
    layers[0] = Some(scanout::Layer {
        iova: IOVAS[n],
        ..layer(scanout::FORMAT_BGRA, WIDTH, HEIGHT, 0, 0)
    });
    let mut request = scanout::Swap {
        id,
        mask: 1,
        background: 0,
        layers,
        clear: false,
    }
    .encode(&scanout::L13_5);
    request[scanout::SWAP_TIME] = 1;
    let out = ap.call("A408", &request, 12);
    assert_eq!(le32(&out, 5), 0, "the swap is taken");
    id
}

/// `A460`: the surface of swap `id` is drawn.
fn notify(ap: &mut Ap, id: u32) {
    let mut input = vec![0; 0x14];
    input[..4].copy_from_slice(&id.to_le_bytes());
    ap.call("A460", &input, 4);
}

/// The swaps that complete at the blanks up to `blank`, each acked.
fn completed(ap: &mut Ap, blank: u64) -> Vec<u32> {
    let mut ids = Vec::new();
    for step in 0..4 {
        ap.asc.tick(blank * FRAME + step);
        for (_, message) in poll(&mut ap.asc) {
            let (tag, input) = async_callback(ap, message);
            assert_eq!(tag, "D589");
            ids.push(le32(&input, 0));
            send(&mut ap.asc, ENDPOINT, msg(CONTEXT_ASYNC, 0, 0, true));
        }
    }
    ids
}

impl Guest {
    fn new() -> Self {
        let ram = GuestMemory::from_ranges(&[(GuestAddress(RAM), 1 << 20)]).unwrap();
        ram.write_obj(dart::pte(L2).to_le(), GuestAddress(L1))
            .unwrap();
        for (n, colour) in COLOURS.into_iter().enumerate() {
            map(&ram, n, true);
            draw(&ram, n, colour);
        }
        let mut dart = Dart::new("apple/dart-disp0", ram.clone(), true);
        dart.set_boot_streams(&[(0, dart::ttbr(L1))]);
        let dart = Arc::new(Mutex::new(dart));
        let mut ap = Ap::new();
        let kept = dart.clone();
        ap.asc = dcp(&ap.memory).keeping_with(Arc::new(move |iova, bytes: &mut [u8]| {
            kept.lock().unwrap().display_read(0, iova, bytes)
        }));
        boot_rtkit(&mut ap.asc);
        ap.set_shmem();
        let middle = Hook::default();
        let read: DmaRead = {
            let (dart, middle) = (dart.clone(), middle.clone());
            let half = u64::from(WIDTH * HEIGHT * 4 / 2);
            Arc::new(move |iova, bytes: &mut [u8]| {
                if IOVAS.iter().any(|at| iova == at + half)
                    && let Some(guest) = middle.lock().unwrap().take()
                {
                    guest();
                }
                dart.lock().unwrap().display_read(0, iova, bytes)
            })
        };
        let geometry = Geometry {
            base: RAM,
            width: 64,
            height: 32,
            stride: 256,
        };
        let display =
            BootFramebuffer::new(ram.clone(), geometry).with_dcp(ap.asc.scanout().unwrap(), read);
        Self {
            ram,
            dart,
            ap: Arc::new(Mutex::new(ap)),
            display,
            middle,
        }
    }

    /// Surface `n` is on the display, and its swap has completed.
    fn shows(&mut self, n: usize, blank: u64) {
        let ap = &mut self.ap.lock().unwrap();
        let id = show(ap, n);
        ap.asc.tick(blank * FRAME - 1);
        assert_eq!(completed(ap, blank), [id]);
    }

    /// While the display reads the first surface, the guest shows the
    /// second one, a blank passes, and `back` is what the guest does with
    /// the first surface once that swap has completed. Whether it had.
    fn replaces_in_the_middle(
        &mut self,
        back: impl Fn(&GuestMemory) + Send + 'static,
    ) -> Arc<Mutex<Option<bool>>> {
        let done = Arc::new(Mutex::new(None));
        let (ram, ap, told) = (self.ram.clone(), self.ap.clone(), done.clone());
        *self.middle.lock().unwrap() = Some(Box::new(move || {
            let ap = &mut ap.lock().unwrap();
            let id = show(ap, 1);
            ap.asc.tick(3 * FRAME - 1);
            let has = completed(ap, 3).contains(&id);
            if has {
                back(&ram);
            }
            *told.lock().unwrap() = Some(has);
        }));
        done
    }

    /// The colours in the rows of the surface on the display.
    fn picture(&mut self) -> Vec<[u8; 3]> {
        let frame = self.display.frame();
        let stride = frame.mode.stride as usize;
        let mut rows: Vec<[u8; 3]> = (0..HEIGHT as usize)
            .map(|y| frame.pixels[y * stride..y * stride + 3].try_into().unwrap())
            .collect();
        rows.dedup();
        rows
    }

    /// The error that the guest's DART driver finds.
    fn faulted(&self) -> bool {
        self.dart.lock().unwrap().read_register(reg::ERROR) & ERROR_FLAG != 0
    }
}

fn rgb(colour: [u8; 4]) -> [u8; 3] {
    colour[..3].try_into().unwrap()
}

/// G1000: the guest unmaps the surface that a swap replaced while the host
/// reads it. The swap completes only after the read, so the guest still has
/// the surface mapped, and the read is whole.
#[test]
fn a_replaced_surface_is_not_unmapped_under_a_read_of_the_display() {
    let mut guest = Guest::new();
    guest.shows(0, 1);
    let had = guest.replaces_in_the_middle(|ram| map(ram, 0, false));
    assert_eq!(guest.picture(), [rgb(COLOURS[0])]);
    assert!(!guest.faulted(), "a DART error for the guest");
    assert_eq!(*had.lock().unwrap(), Some(false), "D589 inside the read");

    // The read is over: the swap completes without another blank, and the
    // next picture is the second surface.
    let done = completed(&mut guest.ap.lock().unwrap(), 3);
    assert_eq!(done.len(), 1);
    map(&guest.ram, 0, false);
    assert_eq!(guest.picture(), [rgb(COLOURS[1])]);
    assert!(!guest.faulted());
}

/// G1001: the guest draws the next picture into the surface that a swap
/// replaced while the host reads it. No picture is of two.
#[test]
fn a_replaced_surface_is_not_drawn_into_under_a_read_of_the_display() {
    let mut guest = Guest::new();
    guest.shows(0, 1);
    guest.replaces_in_the_middle(|ram| draw(ram, 0, REUSED));
    assert_eq!(guest.picture(), [rgb(COLOURS[0])]);
}

/// G1000: a surface that is gone between two reads. The host's read is no
/// fault for the guest, and the last picture stays until the next swap.
#[test]
fn a_surface_that_is_gone_keeps_the_last_picture_with_no_fault() {
    let mut guest = Guest::new();
    guest.shows(0, 1);
    assert_eq!(guest.picture(), [rgb(COLOURS[0])]);
    map(&guest.ram, 0, false);
    let frame = guest.display.frame();
    assert!(frame.damage.is_empty(), "nothing changed");
    assert_eq!(guest.picture(), [rgb(COLOURS[0])]);
    assert!(!guest.faulted(), "a DART error for the guest");
    guest.shows(1, 3);
    assert_eq!(guest.picture(), [rgb(COLOURS[1])]);
}

/// A swap that names an address with no page is a DART fault, as a real
/// display makes it, with no read of the host. While the display is off, or
/// its stream has no tables, it reads nothing and nothing faults.
#[test]
fn a_swap_of_a_surface_that_is_not_mapped_faults_without_a_viewer() {
    let mut guest = Guest::new();
    let fetch: DmaRead = {
        let dart = guest.dart.clone();
        Arc::new(move |iova, bytes: &mut [u8]| {
            let dart = dart.lock().unwrap();
            dart.display_fetch(0, iova, bytes.len() as u64)
        })
    };
    let mut ap = Ap::new();
    ap.asc = dcp(&ap.memory).fetching_with(fetch);
    boot_rtkit(&mut ap.asc);
    ap.set_shmem();
    guest.ap = Arc::new(Mutex::new(ap));

    guest.shows(0, 1);
    assert!(!guest.faulted(), "a surface that is mapped");
    map(&guest.ram, 1, false);
    set_power_state(&mut guest.ap.lock().unwrap(), false);
    show(&mut guest.ap.lock().unwrap(), 1);
    assert!(!guest.faulted(), "the display is off");
    set_power_state(&mut guest.ap.lock().unwrap(), true);
    show(&mut guest.ap.lock().unwrap(), 1);
    assert!(guest.faulted(), "the display is on");
    let dart = guest.dart.lock().unwrap();
    assert_eq!(dart.read_register(reg::ERROR_ADDR_LO), IOVAS[1] as u32);
}

/// A swap that waits for its fence is not on the display and does not
/// complete until `A460` names it, and a swap behind it waits too. An `A460`
/// for another swap changes nothing. A snapshot keeps the wait.
#[test]
fn a_swap_comes_on_the_display_when_its_surface_is_drawn() {
    let mut guest = Guest::new();
    guest.shows(0, 1);
    let ap = guest.ap.clone();
    let second = show_fenced(&mut ap.lock().unwrap(), 1);
    // The GPU has drawn the upper half.
    let half = COLOURS[0].repeat((WIDTH * HEIGHT / 2) as usize);
    let lower = GuestAddress(PICTURES[1] + PAGE);
    guest.ram.write_slice(&half, lower).unwrap();
    assert_eq!(guest.picture(), [rgb(COLOURS[0])], "the picture before it");
    let third = show(&mut ap.lock().unwrap(), 1);
    assert_eq!(
        guest.picture(),
        [rgb(COLOURS[0])],
        "the one behind it waits"
    );
    {
        let ap = &mut ap.lock().unwrap();
        notify(ap, second - 1);
        ap.asc.tick(3 * FRAME - 1);
        assert!(completed(ap, 3).is_empty(), "the fence is still to come");
        assert_eq!(ap.asc.iomfb().unwrap().owed(), 2);
        let saved = ap.asc.save_state().unwrap();
        ap.asc.restore_state(&saved).unwrap();
        assert_eq!(ap.asc.iomfb().unwrap().owed(), 2);
    }

    draw(&guest.ram, 1, COLOURS[1]);
    {
        let ap = &mut ap.lock().unwrap();
        notify(ap, second);
        ap.asc.tick(5 * FRAME - 1);
        assert_eq!(completed(ap, 5), [second, third], "in their order");
    }
    assert_eq!(guest.picture(), [rgb(COLOURS[1])]);
    assert!(!guest.faulted());

    // An abort drops a swap that waits, and its late fence is nothing.
    let ap = &mut ap.lock().unwrap();
    let last = show_fenced(ap, 0);
    ap.call("A467", &[0; 16], 20);
    notify(ap, last);
    assert_eq!(ap.asc.iomfb().unwrap().owed(), 0);
}

/// The 13.5 driver gives the time at which the fence was done. Such a swap is
/// on the display at once, and so is one of Linux, which gives no times.
#[test]
fn a_swap_waits_only_while_its_request_has_no_time_of_its_fence() {
    let request = |time: u8, fence: u8| {
        let mut request = vec![0; scanout::L13_5.submit];
        request[scanout::SWAP_TIME] = time;
        request[scanout::SWAP_FENCE_TIME] = fence;
        scanout::waits(&scanout::L13_5, &request)
    };
    assert!(request(1, 0), "the GPU still draws");
    assert!(!request(1, 1), "the GPU was done before the submit");
    assert!(!request(0, 0), "Linux");
}

/// While the GPU still draws the surface of a swap, the swap before it stays
/// on the display, and the guest does not hear that it was replaced: the 13.5
/// driver ends the fence of a swap whose successor is complete (card #3182).
#[test]
fn a_swap_that_the_gpu_still_draws_completes_nothing() {
    let mut guest = Guest::new();
    guest.shows(0, 1);
    let ap = guest.ap.clone();
    let (second, third) = {
        let ap = &mut ap.lock().unwrap();
        (show_fenced(ap, 1), show_fenced(ap, 0))
    };
    for blank in 2..6 {
        assert_eq!(guest.picture(), [rgb(COLOURS[0])], "the picture before");
        let ap = &mut ap.lock().unwrap();
        ap.asc.tick(blank * FRAME - 1);
        assert!(completed(ap, blank).is_empty(), "blank {blank}");
    }
    draw(&guest.ram, 1, COLOURS[1]);
    {
        let ap = &mut ap.lock().unwrap();
        notify(ap, second);
        ap.asc.tick(7 * FRAME - 1);
        assert_eq!(completed(ap, 7), [second], "the third is not drawn");
    }
    assert_eq!(guest.picture(), [rgb(COLOURS[1])]);
    let ap = &mut ap.lock().unwrap();
    notify(ap, third);
    ap.asc.tick(9 * FRAME - 1);
    assert_eq!(completed(ap, 9), [third]);
}

/// While the GPU ends no job, a swap waits for its fence no longer than one
/// job may take, and a snapshot keeps the time. What is shown then is
/// [`a_swap_that_is_given_up_leaves_the_finished_picture`].
#[test]
fn a_swap_whose_fence_never_comes_is_given_up_after_the_limit() {
    let guest = Guest::new();
    let ap = &mut guest.ap.lock().unwrap();
    let id = show_fenced(ap, 1);
    let start = 2 * FRAME;
    ap.asc.tick(start);
    ap.asc.tick(start + scanout::FENCE_LIMIT_NS / 2);
    let saved = ap.asc.save_state().unwrap();
    ap.asc.restore_state(&saved).unwrap();
    ap.asc.tick(start + scanout::FENCE_LIMIT_NS - 1);
    let end = (start + scanout::FENCE_LIMIT_NS) / FRAME;
    assert_eq!(completed(ap, end - 1), [0; 0], "it still waits");
    ap.asc.tick(start + scanout::FENCE_LIMIT_NS);
    assert_eq!(completed(ap, end + 2), [id]);
}

/// Card #3573: a swap can stand behind a row of renders, each of them in its
/// own time. So the limit begins again with each job of the GPU that ends, and
/// a fence after more than the limit still finds its swap. A guest whose small
/// jobs never end holds the display for [`scanout::FENCE_TOTAL_NS`] at most.
#[test]
fn a_swap_waits_while_the_gpu_ends_jobs_and_not_for_ever() {
    const STEP: u64 = scanout::FENCE_LIMIT_NS / 4;
    let guest = Guest::new();
    let jobs = Arc::new(AtomicU64::new(7));
    let ap = &mut guest.ap.lock().unwrap();
    ap.asc.set_job_count(jobs.clone());
    let busy = |ap: &mut Ap, from: u64, steps: u64| {
        for step in 0..steps {
            jobs.fetch_add(1, Ordering::Relaxed);
            ap.asc.tick(from + step * STEP);
        }
        from + (steps - 1) * STEP
    };

    // Two and a half times the limit of work, and then the fence.
    let first = show_fenced(ap, 1);
    let now = busy(ap, 0, 11);
    assert_eq!(ap.asc.iomfb().unwrap().owed(), 1);
    assert_eq!(completed(ap, now / FRAME + 1), [0; 0], "it still waits");
    notify(ap, first);
    ap.asc.tick((now / FRAME + 3) * FRAME - 1);
    assert_eq!(completed(ap, now / FRAME + 3), [first]);

    // The work stops: the limit counts from the last job.
    let second = show_fenced(ap, 0);
    let last = busy(ap, 100 * STEP, 5);
    ap.asc.tick(last + scanout::FENCE_LIMIT_NS - 1);
    let blank = (last + scanout::FENCE_LIMIT_NS) / FRAME;
    assert_eq!(completed(ap, blank - 1), [0; 0]);
    ap.asc.tick(last + scanout::FENCE_LIMIT_NS);
    assert_eq!(completed(ap, blank + 2), [second]);

    // The work never stops.
    let third = show_fenced(ap, 1);
    let steps = scanout::FENCE_TOTAL_NS / STEP;
    let from = 200 * STEP;
    let now = busy(ap, from, steps);
    assert_eq!(completed(ap, now / FRAME), [0; 0], "it still waits");
    jobs.fetch_add(1, Ordering::Relaxed);
    ap.asc.tick(from + scanout::FENCE_TOTAL_NS);
    let blank = (from + scanout::FENCE_TOTAL_NS) / FRAME;
    assert_eq!(completed(ap, blank + 2), [third]);
}

/// Card #3573: a swap that is given up completes for the guest, and the display
/// keeps the last finished picture, not the unfinished surface. The guest
/// has the old surface back then and draws into it or unmaps it. The fence
/// that comes after all shows the new one, and so does a later swap.
#[test]
fn a_swap_that_is_given_up_leaves_the_finished_picture() {
    let mut guest = Guest::new();
    guest.shows(0, 1);
    let ap = guest.ap.clone();
    let give_up = |start: u64, n: usize| {
        let ap = &mut ap.lock().unwrap();
        let id = show_fenced(ap, n);
        ap.asc.tick(start * FRAME);
        ap.asc.tick(start * FRAME + scanout::FENCE_LIMIT_NS);
        let blank = start + scanout::FENCE_LIMIT_NS / FRAME;
        let completed = completed(ap, blank + 2);
        assert_eq!(completed.last(), Some(&id), "the guest gets its answer");
        id
    };

    let second = give_up(2, 1);
    draw(&guest.ram, 0, REUSED);
    assert_eq!(guest.picture(), [rgb(COLOURS[0])], "drawn into again");
    map(&guest.ram, 0, false);
    assert_eq!(guest.picture(), [rgb(COLOURS[0])], "unmapped");
    assert!(!guest.faulted());

    // The next one is given up too: the same picture stays, and the late
    // fence of the first of the two says nothing of the surface on top.
    map(&guest.ram, 0, true);
    let third = give_up(2000, 0);
    notify(&mut ap.lock().unwrap(), second);
    assert_eq!(guest.picture(), [rgb(COLOURS[0])]);
    notify(&mut ap.lock().unwrap(), third);
    assert_eq!(guest.picture(), [rgb(REUSED)], "drawn after all");

    give_up(4000, 1);
    draw(&guest.ram, 0, COLOURS[0]);
    assert_eq!(guest.picture(), [rgb(REUSED)]);
    show(&mut ap.lock().unwrap(), 1);
    assert_eq!(guest.picture(), [rgb(COLOURS[1])], "a later swap");

    // A mode of another size reads the surface again.
    give_up(6000, 0);
    let ap = &mut ap.lock().unwrap();
    let scene = |ap: &Ap| ap.asc.scanout().unwrap().lock().clone().unwrap();
    assert!(scene(ap).kept[0].is_some());
    let mode = [COLOR_MODE, MODES[1].id].map(u32::to_le_bytes).concat();
    ap.call("A412", &mode, 4);
    assert!(scene(ap).kept[0].is_none());
}

/// A command of one of the driver's threads on `context`, with nothing but its
/// ack as the DCP's next message: its output.
fn command(ap: &mut Ap, context: u8, tag: &str, input: &[u8], out_len: u32) -> Vec<u8> {
    let at = tx_offset(context).unwrap();
    let mut packet = wire_tag(tag).to_vec();
    packet.extend_from_slice(&(input.len() as u32).to_le_bytes());
    packet.extend_from_slice(&out_len.to_le_bytes());
    packet.extend_from_slice(input);
    packet.resize(packet.len() + out_len as usize, 0);
    ap.poke(at, &packet);
    send(
        &mut ap.asc,
        ENDPOINT,
        msg(context, packet.len() as u32, 0, false),
    );
    assert_eq!(ap.answer(), ack(context), "context {context}");
    ap.peek(at + HEADER + input.len() as u64, out_len as usize)
}

/// Three threads of the 13.5 driver can have a command open at a time: the
/// third one goes on context 10. With no answer its caller waits for ever
/// (stop G1162, card #3182).
#[test]
fn a_third_command_at_a_time_is_answered_on_its_own_context() {
    let mut ap = Ap::new();
    ap.set_shmem();
    let ids = [CONTEXT_CMD, CONTEXT_OOBCMD, CONTEXT_CMD_3].map(|context| {
        let input = [0; scanout::START_SIZE];
        le32(
            &command(&mut ap, context, "A407", &input, input.len() as u32),
            0,
        )
    });
    assert!(ids.is_sorted_by(|a, b| a + 1 == *b), "{ids:?}");
}

/// A swap that waits for its fence keeps no call open: commands on all three
/// contexts are answered at once, and the `A460` that names the swap can come
/// on any of them (stop G1162, card #3182).
#[test]
fn a_swap_that_waits_for_its_fence_holds_up_no_command() {
    for context in [CONTEXT_CMD, CONTEXT_OOBCMD, CONTEXT_CMD_3] {
        let mut guest = Guest::new();
        guest.shows(0, 1);
        draw(&guest.ram, 1, COLOURS[1]);
        let ap = guest.ap.clone();
        let id = show_fenced(&mut ap.lock().unwrap(), 1);
        for other in [CONTEXT_CMD, CONTEXT_OOBCMD, CONTEXT_CMD_3] {
            let input = [0; scanout::START_SIZE];
            command(&mut ap.lock().unwrap(), other, "A407", &input, 0x18);
        }
        assert_eq!(guest.picture(), [rgb(COLOURS[0])], "it waits");
        let mut input = [0; 0x14];
        input[..4].copy_from_slice(&id.to_le_bytes());
        command(&mut ap.lock().unwrap(), context, "A460", &input, 4);
        assert_eq!(guest.picture(), [rgb(COLOURS[1])], "context {context}");
    }
}

/// A call that waits for the answer to a callback stays open while a command
/// on another context comes and gets its own ack (stop G1162, card #3182).
#[test]
fn a_command_beside_an_open_callback_ends_only_itself() {
    let mut ap = Ap::new();
    ap.set_shmem();
    ap.push("A401", &[], 4);
    let message = ap.answer();
    let open = ap.callback(message);
    let depth = ap.asc.iomfb().unwrap().depth();
    for context in [CONTEXT_OOBCMD, CONTEXT_CMD_3] {
        command(&mut ap, context, "A411", &[], 4);
        assert_eq!(ap.asc.iomfb().unwrap().depth(), depth, "context {context}");
    }
    ap.ack(&open, &[1]);
    let next = ap.answer();
    assert_ne!(ap.callback(next).tag, open.tag, "the next callback");
}
