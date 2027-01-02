//! The walk of the CDM stream (card GZ14, GP-e): streams written here in
//! the form of Mesa's GL driver (`agx_batch_init_state`, `agx_cdm_launch`,
//! `agx_cdm_barrier`, read for facts under D3), walked to their launches,
//! a test per mode with the grid each gives, and the refusals of GD8.

use super::cdm::{self, Grid, Size, block, mode};
use super::cmdbuf::by_name;

/// The context's memory of a test: bytes from `BASE` on.
const BASE: u64 = 0x1_0000_0000;
/// Where the indirect words are, after the stream.
const WORDS: u64 = BASE + 0x1000;
/// A kernel's USC word list, relative to the USC base: 64-aligned.
const PIPELINE: u64 = 0x4_2c0;

struct Memory {
    bytes: Vec<u8>,
}

impl Memory {
    fn new() -> Self {
        Self {
            bytes: vec![0; 0x4000],
        }
    }

    fn at(&mut self, va: u64, bytes: &[u8]) {
        let at = (va - BASE) as usize;
        self.bytes[at..at + bytes.len()].copy_from_slice(bytes);
    }

    fn words(&mut self, va: u64, words: &[u32]) {
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        self.at(va, &bytes);
    }

    fn reader(&self) -> impl FnMut(u64, &mut [u8]) -> Result<(), String> + '_ {
        |at: u64, buf: &mut [u8]| {
            let from = at
                .checked_sub(BASE)
                .filter(|o| (*o as usize) + buf.len() <= self.bytes.len())
                .ok_or_else(|| "not mapped".to_string())? as usize;
            buf.copy_from_slice(&self.bytes[from..from + buf.len()]);
            Ok(())
        }
    }

    fn walk(&self, va: u64) -> Result<Vec<cdm::Launch>, String> {
        cdm::walk(&mut self.reader(), va)
    }

    fn grid(&self, launch: &cdm::Launch) -> Result<Grid, String> {
        cdm::grid(&mut self.reader(), launch)
    }
}

pub(super) fn pack(name: &str, values: &[(&str, u64)]) -> Vec<u8> {
    by_name(name).pack(values)
}

fn xyz(name: &str, v: [u32; 3]) -> Vec<u8> {
    pack(
        name,
        &[
            ("X", u64::from(v[0])),
            ("Y", u64::from(v[1])),
            ("Z", u64::from(v[2])),
        ],
    )
}

/// A stream being written: blocks one after the other.
pub(super) struct Stream {
    pub(super) words: Vec<u8>,
}

impl Stream {
    pub(super) fn new() -> Self {
        Self { words: Vec::new() }
    }

    fn push(&mut self, bytes: &[u8]) -> &mut Self {
        self.words.extend_from_slice(bytes);
        self
    }

    /// The barrier Mesa puts first in a compute batch on the M1, one
    /// cluster (`agx_batch_init_state`).
    pub(super) fn first_barrier(&mut self) -> &mut Self {
        let b = pack(
            "CDM Barrier",
            &[
                ("USC cache inval", 1),
                ("Unk 5", 1),
                ("Unk 6", 1),
                ("Unk 8", 1),
            ],
        );
        self.push(&b)
    }

    /// The barrier Mesa writes after every launch (`agx_cdm_barrier`).
    pub(super) fn barrier(&mut self) -> &mut Self {
        let mut values = vec![("USC cache inval", 1)];
        let names: Vec<String> = (0..=19)
            .filter(|&n| n != 3)
            .map(|n| format!("Unk {n}"))
            .collect();
        for n in &names {
            values.push((n.as_str(), 1));
        }
        let b = pack("CDM Barrier", &values);
        self.push(&b)
    }

    fn words01(&mut self, mode: u64) -> &mut Self {
        let parts = [
            pack(
                "CDM Launch Word 0",
                &[
                    ("Uniform register count", 64),
                    ("Texture state register count", 8),
                    ("Preshader register count", 16),
                    ("Mode", mode),
                ],
            ),
            pack("CDM Launch Word 1", &[("Pipeline", PIPELINE)]),
        ];
        self.push(&parts.concat())
    }

    pub(super) fn direct(&mut self, global: [u32; 3], local: [u32; 3]) -> &mut Self {
        self.words01(mode::DIRECT);
        let parts = [xyz("CDM Global size", global), xyz("CDM Local size", local)];
        self.push(&parts.concat())
    }

    fn indirect_address(va: u64) -> Vec<u8> {
        pack(
            "CDM Indirect",
            &[("Address hi", va >> 32), ("Address lo", va & 0xffff_ffff)],
        )
    }

    pub(super) fn indirect_global(&mut self, va: u64, local: [u32; 3]) -> &mut Self {
        self.words01(mode::INDIRECT_GLOBAL);
        let parts = [Self::indirect_address(va), xyz("CDM Local size", local)];
        self.push(&parts.concat())
    }

    fn indirect_local(&mut self, va: u64) -> &mut Self {
        self.words01(mode::INDIRECT_LOCAL);
        self.push(&Self::indirect_address(va))
    }

    fn link(&mut self, target: u64, with_return: bool) -> &mut Self {
        let b = pack(
            "CDM Stream Link",
            &[
                ("Target hi", target >> 32),
                ("Target lo", target & 0xffff_ffff),
                ("With return", u64::from(with_return)),
            ],
        );
        self.push(&b)
    }

    fn ret(&mut self) -> &mut Self {
        let b = pack("CDM Stream Return", &[]);
        self.push(&b)
    }

    pub(super) fn terminate(&mut self) -> &mut Self {
        let b = pack("CDM Stream Terminate", &[]);
        self.push(&b)
    }
}

/// `glDispatchCompute(3, 2, 1)` of a kernel of 8 by 4 threads, as the GL
/// driver writes it: the batch's barrier, the launch, its barrier, the
/// terminate.
fn one_dispatch() -> Stream {
    let mut s = Stream::new();
    s.first_barrier()
        .direct([24, 8, 1], [8, 4, 1])
        .barrier()
        .terminate();
    s
}

/// The parts of a dispatch of `groups` from group 0, each at most as
/// large as `sizes` gives after the part before it; and that they cover
/// every group once, in order.
fn parts(groups: [u32; 3], mut sizes: impl FnMut(&cdm::Part) -> u64, first: u64) -> Vec<cdm::Part> {
    let total: u64 = groups.iter().map(|&g| u64::from(g)).product();
    let mut out = Vec::new();
    let (mut start, mut max) = (0, first);
    let mut seen = vec![false; total as usize];
    while start < total {
        let part = cdm::part(groups, start, max);
        assert!(
            part.groups() >= 1 && part.groups() <= max.max(1),
            "{part:?} of {max}"
        );
        // GZ28y: no axis of a part passes the host's limit.
        assert!(part.count.iter().all(|&c| c <= cdm::MAX_GROUPS), "{part:?}");
        for z in 0..part.count[2] {
            for y in 0..part.count[1] {
                for x in 0..part.count[0] {
                    let (x, y, z) = (part.base[0] + x, part.base[1] + y, part.base[2] + z);
                    assert!(x < groups[0] && y < groups[1] && z < groups[2], "{part:?}");
                    let n = u64::from(x)
                        + u64::from(groups[0])
                            * (u64::from(y) + u64::from(groups[1]) * u64::from(z));
                    assert!(
                        n >= start && n < start + part.groups(),
                        "{part:?} from {start}"
                    );
                    assert!(!seen[n as usize], "group {n} twice");
                    seen[n as usize] = true;
                }
            }
        }
        start += part.groups();
        max = sizes(&part);
        out.push(part);
    }
    assert!(seen.iter().all(|s| *s));
    out
}

/// F3 of `GZ27-REPORT.md` (#1882): dEQP's
/// `non_resident_buffer_copy_src_alloc_none_16777216` copies 16 MiB with
/// one launch of 1,048,576 threads in groups of 32, which ran 2.04 s as one
/// submission on RADV, past amdgpu's `lockup_timeout` of 2 s, and the next
/// case (`..._alloc_none_65536`) lost the device at its first submission.
/// Split, its 32,768 groups start with a part of 2,048 threads, 64 groups
/// (#1889: sized before any rate is known, no longer 1,024 groups); at the
/// rate RADV gave (2 s for the whole launch) the next is eight times that,
/// and each later part is sized to [`cdm::PART_TARGET_NS`] on the device,
/// 803 groups (#1937: half of [`cdm::SUBMISSION_BOUND_NS`], where #1882
/// aimed at 250 ms on the host). The host's time of the first part holds
/// 340 ms of the driver's start-up (G16 of GZ27i), which does not shrink
/// the second.
#[test]
fn the_16_mib_copy_of_non_resident_buffer_copy_src_runs_in_parts_below_the_host_limit() {
    let grid = Grid {
        global: [1 << 20, 1, 1],
        local: [32, 1, 1],
    };
    assert_eq!(grid.group_count(), 32_768);
    // RADV's rate: 2.04 s for 32,768 groups.
    let ns_per_group = 2_040_000_000 / 32_768;
    let mut n = 0;
    let got = parts(
        grid.groups(),
        |p| {
            let device_ns = p.groups() * ns_per_group;
            let start_up = if n == 0 { 340_000_000 } else { 1_500_000 };
            n += 1;
            cdm::next_part(
                p.groups(),
                cdm::SubmissionTime {
                    host_ns: device_ns + start_up,
                    device_ns: Some(device_ns),
                },
            )
        },
        cdm::first_part(grid.threads_per_group()),
    );
    assert_eq!(got[0].count, [64, 1, 1]);
    for p in &got {
        assert!(p.groups() * ns_per_group <= cdm::PART_TARGET_NS, "{p:?}");
    }
    const { assert!(cdm::PART_TARGET_NS < cdm::SUBMISSION_BOUND_NS) };
    assert_eq!(got[1].base, [64, 0, 0]);
    assert_eq!(got[1].count, [512, 1, 1]);
    assert_eq!(got[2].base, [576, 0, 0]);
    assert_eq!(got[2].count, [803, 1, 1]);
    assert_eq!(got.len(), 43, "{got:?}");
    // The 64 KiB case's launch, 128 groups, stays one dispatch.
    let small = Grid {
        global: [4096, 1, 1],
        local: [32, 1, 1],
    };
    assert_eq!(
        cdm::part(small.groups(), 0, small.group_count()),
        cdm::Part {
            base: [0; 3],
            count: [128, 1, 1]
        }
    );
}

/// A part takes whole planes when it starts a plane and one fits, whole
/// rows when it starts a row and one fits, else a run of one row; the
/// parts of any grid cover each group once, in order.
#[test]
fn the_parts_of_a_grid_are_planes_rows_or_runs_and_cover_it_once() {
    assert_eq!(
        cdm::part([10, 4, 6], 0, 100),
        cdm::Part {
            base: [0, 0, 0],
            count: [10, 4, 2]
        }
    );
    assert_eq!(
        cdm::part([10, 4, 6], 80, 25),
        cdm::Part {
            base: [0, 0, 2],
            count: [10, 2, 1]
        }
    );
    assert_eq!(
        cdm::part([10, 4, 6], 83, 25),
        cdm::Part {
            base: [3, 0, 2],
            count: [7, 1, 1]
        }
    );
    assert_eq!(
        cdm::part([10, 4, 6], 30, 25),
        cdm::Part {
            base: [0, 3, 0],
            count: [10, 1, 1]
        }
    );
    assert_eq!(
        cdm::part([10, 4, 6], 0, 7),
        cdm::Part {
            base: [0, 0, 0],
            count: [7, 1, 1]
        }
    );
    for groups in [[1, 1, 1], [7, 1, 1], [10, 4, 6], [3, 65535, 1], [5, 3, 9]] {
        for size in [1, 2, 5, 9, 31, 1000] {
            parts(groups, |_| size, size);
        }
        // Sizes that change from part to part, as the host's rate does.
        let mut n = 0;
        parts(
            groups,
            |p| {
                n += 1;
                (p.groups() * 3 + n) % 17 + 1
            },
            4,
        );
    }
}

/// GZ28y: a launch of more thread groups on an axis than the host's
/// [`cdm::MAX_GROUPS`] (dEQP's `precision_fconvert.f16_to_f32_size_1`
/// launches 66,264 on axis 0) runs in parts of at most that many on each
/// axis, which still cover every group once, in order.
#[test]
fn a_part_has_at_most_the_hosts_groups_on_each_axis() {
    assert_eq!(
        cdm::part([66264, 1, 1], 0, 1 << 20),
        cdm::Part {
            base: [0, 0, 0],
            count: [65535, 1, 1]
        }
    );
    assert_eq!(
        cdm::part([66264, 1, 1], 65535, 1 << 20),
        cdm::Part {
            base: [65535, 0, 0],
            count: [729, 1, 1]
        }
    );
    assert_eq!(
        cdm::part([2, 70000, 1], 0, 1 << 20),
        cdm::Part {
            base: [0, 0, 0],
            count: [2, 65535, 1]
        }
    );
    assert_eq!(
        cdm::part([3, 2, 70000], 0, 1 << 20),
        cdm::Part {
            base: [0, 0, 0],
            count: [3, 2, 65535]
        }
    );
    for groups in [[66264, 1, 1], [70000, 2, 1], [2, 70000, 1], [3, 2, 70000]] {
        for size in [1000, 70000, 1 << 20] {
            parts(groups, |_| size, size);
        }
        // Sizes that change from part to part, as the host's rate does.
        let mut n = 0;
        parts(
            groups,
            |p| {
                n += 1;
                (p.groups() * 3 + n) % 17 + 1
            },
            4,
        );
    }
}

/// #1889: the first part of a launch holds 2,048 threads, at least one
/// group, before any rate of the launch is known: no more than a GPU runs
/// at one time, so its time is about that of one thread, which the budget
/// of its steps bounds.
#[test]
fn the_first_part_of_a_launch_is_sized_from_a_safe_start() {
    assert_eq!(cdm::first_part(32), 64);
    assert_eq!(cdm::first_part(1), cdm::FIRST_PART_THREADS);
    assert_eq!(cdm::first_part(1024), 2);
    // A group larger than the start is still one part of one group.
    assert_eq!(cdm::first_part(4096), 1);
    assert_eq!(cdm::first_part(0), cdm::FIRST_PART_THREADS);
    // 1,024 groups of 32 threads, which #1882 ran as the first part,
    // are 32,768 threads: sixteen times the start.
    assert_eq!(1024 * 32 / cdm::first_part(32) / 32, 16);
}

/// The next part holds what the target time holds at the rate of the last
/// part, at most eight times it and at least one group.
#[test]
fn the_next_part_follows_the_rate_of_the_last() {
    let target = cdm::PART_TARGET_NS;
    let on_device = |device_ns| cdm::SubmissionTime {
        host_ns: device_ns + 1_000_000,
        device_ns: Some(device_ns),
    };
    // 1,024 groups in an eighth of the target: eight times as many.
    assert_eq!(cdm::next_part(1024, on_device(target / 8)), 8192);
    // 1,024 groups in a millisecond: capped at eight times.
    assert_eq!(cdm::next_part(1024, on_device(1_000_000)), 8192);
    // In twice the target: half as many.
    assert_eq!(cdm::next_part(1024, on_device(2 * target)), 512);
    // One group past any target: still one.
    assert_eq!(cdm::next_part(1, on_device(100 * target)), 1);
    // No time measured: the cap.
    assert_eq!(cdm::next_part(3, on_device(0)), 24);
}

/// #1937 (N1 of #1928's review): the parts of a split launch are sized
/// from the device's time, as the budget of steps is, and aim under
/// [`cdm::SUBMISSION_BOUND_NS`]. GZ27j measured parts of 240 ms on RADV's
/// device in `sparse_binding_aliased.buffer_size_2_24`, sized from the
/// host's time to 250 ms: the part after such a part is cut to what half
/// the bound holds at its rate. A first part whose host time holds the
/// driver's start-up grows as its device time says, and the host's time
/// sizes the part only where the queue writes no timestamps.
#[test]
fn the_parts_of_a_split_launch_are_sized_from_the_device_under_the_bound() {
    let bound = cdm::SUBMISSION_BOUND_NS;
    assert_eq!(cdm::PART_TARGET_NS, bound / 2);
    // GZ27j's part: 240 ms on the device for 1,000 groups.
    let slow = cdm::SubmissionTime {
        host_ns: 241_000_000,
        device_ns: Some(240_000_000),
    };
    let next = cdm::next_part(1000, slow);
    assert_eq!(next, 208);
    assert!(next * 240_000_000 / 1000 <= bound / 2);
    // RADV's first submission: 340 ms of start-up on the host around a
    // job of 4 ms on the device (G16 of GZ27i). The device's time grows
    // the part to the cap; the host's would cut it to nine groups.
    let first = cdm::SubmissionTime {
        host_ns: 344_000_000,
        device_ns: Some(4_000_000),
    };
    assert_eq!(cdm::next_part(64, first), 512);
    let untimed = cdm::SubmissionTime {
        host_ns: 344_000_000,
        device_ns: None,
    };
    assert_eq!(cdm::next_part(64, untimed), 9);
    // A launch whose groups cost more in each part than in the one before,
    // up to twice as much, still holds the bound on the device in every
    // part after the first.
    for ns_per_group in [10_000u64, 62_255, 1_000_000, 5_000_000] {
        let mut cost = ns_per_group;
        let mut max = cdm::first_part(32);
        let mut n = 0;
        let mut left: u64 = 1 << 16;
        while left > 0 {
            let groups = max.min(left);
            let device_ns = groups * cost;
            if n > 0 {
                assert!(
                    device_ns <= bound,
                    "{ns_per_group} ns a group: part {n} of {groups} groups took {device_ns} ns"
                );
            }
            left -= groups;
            max = cdm::next_part(
                groups,
                cdm::SubmissionTime {
                    host_ns: device_ns + 1_500_000,
                    device_ns: Some(device_ns),
                },
            );
            // Every second part's groups cost twice as much, up to eight
            // times the first's.
            if n % 2 == 1 && cost < ns_per_group * 8 {
                cost *= 2;
            }
            n += 1;
        }
    }
}

/// #1882: the budget of a thread's steps follows the rate of the last
/// submission in which a thread ran out of it, so that the loop of one
/// thread of `non_resident_buffer_copy_src_alloc_none_16777216` is held to
/// the bound, far below amdgpu's 2 s, and never grows past the most.
#[test]
fn the_budget_of_a_thread_in_non_resident_buffer_copy_src_follows_the_rate_of_a_refusal() {
    let bound = cdm::SUBMISSION_BOUND_NS;
    let most = cdm::MAX_THREAD_STEPS;
    let next = |budget, took, refused| cdm::next_budget(budget, most, took, refused);
    // No thread past its budget in more than half the bound: as it is,
    // however long it took.
    assert_eq!(next(most, 10 * bound, false), most);
    assert_eq!(next(most / 2, bound, false), most / 2);
    // A refusal that took four times the bound: a quarter.
    assert_eq!(next(most, 4 * bound, true), most / 4);
    // A refusal in half the bound grows twice, and never past the most.
    assert_eq!(next(most / 4, bound / 2, true), most / 2);
    assert_eq!(next(most, 1, true), most);
    // Never below one step.
    assert_eq!(next(1, u64::MAX, true), 1);
}

/// N1 of #1882's review (#1889): a budget that a slow submission made
/// small grows back when the submissions after it run fast, twice a
/// submission and never past the most, and a submission that is not fast
/// leaves it. GZ27e's RADV run: the refused first submission of case 48
/// took 513 ms, and a budget of 2^25 would fall to about 6.5 million
/// steps; under the most of #1916, 2^23, it falls to about 1.6 million,
/// and three fast submissions after it bring it back to the most.
#[test]
fn the_budget_grows_back_after_fast_submissions() {
    let bound = cdm::SUBMISSION_BOUND_NS;
    let most = cdm::MAX_THREAD_STEPS;
    let next = |budget, took, refused| cdm::next_budget(budget, most, took, refused);
    let fell = next(most, 513_000_000, true);
    assert!((1_600_000..1_700_000).contains(&fell), "{fell}");
    let mut budget = fell;
    let mut grown = 0;
    while budget < most {
        budget = next(budget, bound / 10, false);
        grown += 1;
    }
    assert_eq!(budget, most);
    assert_eq!(grown, 3, "1.6 million, then twice three times, capped");
    // Twice, at most: a fast submission at the most stays there.
    assert_eq!(next(most / 8, 1, false), most / 4);
    assert_eq!(next(most, 1, false), most);
    // At half the bound it still grows; past it, it stays.
    assert_eq!(next(most / 8, bound / 2, false), most / 4);
    assert_eq!(next(most / 8, bound / 2 + 1, false), most / 8);
    // The budget of a render has its own most.
    let render = cdm::MAX_RENDER_STEPS;
    assert_eq!(cdm::next_budget(render / 2, render, 1, false), render);
    assert_eq!(
        cdm::next_budget(render, render, 2 * bound, true),
        render / 2
    );
}

/// #1928: the first submission of a device has no rule of its own. It is
/// sized by its time on the device, which is its job's: RADV's refused
/// first submission of case 26 took 376 ms on the host and 35.3 ms on the
/// device (G16 of GZ27i), so the budget stays at the most, where its host
/// time would have cut it to about a fifth. Where the queue writes no
/// timestamps, the host's time sizes it.
#[test]
fn the_time_of_a_submission_on_the_device_sizes_the_budget() {
    let most = cdm::MAX_THREAD_STEPS;
    let first = cdm::SubmissionTime {
        host_ns: 376_000_000,
        device_ns: Some(35_300_000),
    };
    assert_eq!(first.budget_ns(), 35_300_000);
    assert_eq!(cdm::next_budget(most, most, first.budget_ns(), true), most);
    let untimed = cdm::SubmissionTime {
        host_ns: 376_000_000,
        device_ns: None,
    };
    let cut = cdm::next_budget(most, most, untimed.budget_ns(), true);
    assert!((2_200_000..2_300_000).contains(&cut), "{cut}");
    // A budget above the most is taken as the most.
    assert_eq!(cdm::next_budget(u64::MAX, most, 1, false), most);
}

/// F2 of #1916's review (#1928): the ticks of two timestamps are masked to
/// the queue's valid bits before their difference, so that bits past them,
/// which Vulkan leaves undefined, give no time, and a counter that wraps
/// between the two gives the ticks between them.
#[test]
fn the_ticks_of_two_timestamps_are_masked_to_their_valid_bits() {
    assert_eq!(cdm::device_ns(100, 1_100, 64, 1.0), 1_000);
    assert_eq!(cdm::device_ns(100, 1_100, 36, 10.0), 10_000);
    // Garbage above 36 valid bits is not time.
    let high = 0xabcd_u64 << 36;
    assert_eq!(cdm::device_ns(high | 100, 1_100, 36, 1.0), 1_000);
    assert_eq!(cdm::device_ns(100, high | 1_100, 36, 1.0), 1_000);
    // A 36-bit counter that wraps between the two.
    let top = (1u64 << 36) - 10;
    assert_eq!(cdm::device_ns(top, 20, 36, 1.0), 30);
    // Unmasked, the wrap would read as almost 2^64 ticks.
    assert!(20u64.wrapping_sub(top) > 1 << 63);
    assert_eq!(cdm::device_ns(u64::MAX - 4, 5, 64, 1.0), 10);
}

/// N2 of #1912's review (#1928): the first submission of a looping launch
/// took 357 ms on RADV's host, at a budget that fast submissions had grown
/// back to 2^25 steps. Now the most is 2^23 steps and the device's time
/// sizes the budget. The test runs the 300 million steps of dEQP's copy of
/// 16 MiB as one thread that saves itself, on a device of a given time a
/// step, whose host adds 340 ms of start-up to the first submission (G16
/// of GZ27i). At GZ27i's 4.2 ns and G2's 9 ns a step every submission,
/// the first included, holds the bound on the device and the budget stays
/// at the most. At slower rates the first one is past the bound, and every
/// one after it holds it, whatever the host's start-up took.
#[test]
fn a_looping_launch_holds_the_bound_on_the_device_from_its_first_submission() {
    let bound = cdm::SUBMISSION_BOUND_NS;
    let most = cdm::MAX_THREAD_STEPS;
    // Picoseconds a step: GZ27i's 4.2 ns, G2's 9 ns, and slower ones.
    for step_ps in [4_200u64, 9_000, 30_000, 120_000] {
        let mut budget = most;
        // The loop needs about 300 million steps (dEQP's copy of 16 MiB).
        let mut left: u64 = 300_000_000;
        let mut n = 0;
        while left > 0 {
            let steps = budget.min(left);
            let device_ns = steps * step_ps / 1000;
            let host_ns = device_ns + if n == 0 { 340_000_000 } else { 1_500_000 };
            if n > 0 || step_ps <= 9_000 {
                assert!(
                    device_ns <= bound + bound / 100,
                    "{step_ps} ps a step: submission {n} took {device_ns} ns on the device"
                );
            }
            let took = cdm::SubmissionTime {
                host_ns,
                device_ns: Some(device_ns),
            };
            left -= steps;
            budget = cdm::next_budget(budget, most, took.budget_ns(), left > 0);
            n += 1;
        }
        if step_ps <= 9_000 {
            // The budget stays at the most: about 36 submissions.
            assert_eq!(budget, most, "{step_ps} ps a step");
        }
    }
}

/// GD28 of GZ31y: a thread of a draw may take a kernel thread's most,
/// whatever the pixels of the render, and the render's count bounds the
/// steps of all of them. The draw of R1's `type.*_frag` cases (GF51) is
/// four corner triangles of 2,048 pixels in a target of 256 by 256, about
/// 8,200 fragments. Under the old share of 65,536 steps a fragment the
/// loops of two operands fit and the 27 others were refused at their
/// share. Under GD28 a fragment of the heaviest, a `vec4` insert at about
/// a million steps (GF53), is under a thread's most, and the render's
/// count alone holds it to the budget: 8,200 such fragments are past it,
/// a `vec2` extract (108,000) is not.
#[test]
fn a_thread_of_a_draw_takes_a_kernel_threads_most_and_the_count_bounds_the_render() {
    let budget = cdm::MAX_RENDER_STEPS;
    let chunk = 1u64 << vmlab_hv_agx::translate::RENDER_CHUNK_SHIFT;
    let limit = u64::from(cdm::render_chunk_limit(budget)) * chunk;
    assert_eq!(limit, budget);
    // The old share of a pixel of the 256 by 256 target.
    let share = budget / (256 * 256);
    assert_eq!(share, 65_536);
    let fragments = 4 * 2048u64;
    for (case, steps, fits) in [
        ("vec3 two operands", 41_000u64, true),
        ("vec2 extract", 108_000, true),
        ("vec3 extract", 242_000, true),
        ("vec4 extract", 430_000, true),
        ("vec4 insert", 1_024_000, false),
    ] {
        assert!(steps < cdm::MAX_THREAD_STEPS, "{case}");
        // Each fragment's steps in chunks, as the count adds them.
        let counted = fragments * (steps / chunk * chunk);
        assert_eq!(counted <= limit, fits, "{case}: {counted} of {limit}");
        if case != "vec3 two operands" {
            assert!(steps > share, "{case} was refused by its share");
        }
    }
    // The bounds of a submission are those of #1889 and #1908: one thread
    // at its most, and the render at its budget.
    assert_eq!(cdm::MAX_THREAD_STEPS, 1 << 23);
    assert!(cdm::MAX_THREAD_STEPS < budget);
}

/// #1908: the render's count bounds a render of any resolution, layers
/// and overdraw, to its limit in chunks, which is the budget to within a
/// chunk and never zero, as the budget shrinks under refusals.
#[test]
fn a_render_at_a_high_resolution_takes_no_more_steps_than_its_budget() {
    let chunk = 1u64 << vmlab_hv_agx::translate::RENDER_CHUNK_SHIFT;
    for budget in [cdm::MAX_RENDER_STEPS, 6_540_824, 1 << 20, 1] {
        let limit = u64::from(cdm::render_chunk_limit(budget));
        assert!(limit * chunk <= budget.max(chunk));
        assert!(limit * chunk + chunk > budget);
    }
    assert_eq!(cdm::render_chunk_limit(cdm::MAX_RENDER_STEPS), 1 << 24);
    assert_eq!(cdm::render_chunk_limit(0), 1);
    assert_eq!(cdm::render_chunk_limit(u64::MAX), u32::MAX);
}

#[test]
fn the_block_types_and_modes_are_the_genxml_values() {
    let blocks = by_name("CDM Launch Word 0").field("Block Type");
    assert_eq!(blocks.exact, Some(u64::from(block::LAUNCH)));
    for (name, value) in [
        ("CDM Stream Link", block::STREAM_LINK),
        ("CDM Stream Terminate", block::STREAM_TERMINATE),
        ("CDM Barrier", block::BARRIER),
        ("CDM Stream Return", block::STREAM_RETURN),
    ] {
        assert_eq!(
            by_name(name).field("Block Type").exact,
            Some(u64::from(value)),
            "{name}"
        );
    }
    let modes = super::cmdbuf::CDM_MODE.values;
    assert_eq!(
        modes,
        &[
            ("Direct", mode::DIRECT),
            ("Indirect global", mode::INDIRECT_GLOBAL),
            ("Indirect local", mode::INDIRECT_LOCAL),
        ]
    );
}

/// Mode `Direct`: the global size in threads, the local size, the counts
/// and the kernel's word list of the launch.
#[test]
fn a_direct_launch_is_one_dispatch_of_its_sizes() {
    let mut m = Memory::new();
    m.at(BASE, &one_dispatch().words);
    let launches = m.walk(BASE).unwrap();
    assert_eq!(launches.len(), 1);
    let l = launches[0];
    assert_eq!(l.at, BASE + 4);
    assert_eq!(l.pipeline, PIPELINE);
    assert_eq!(l.counts.uniforms, 64);
    assert_eq!(l.counts.textures, 8);
    assert_eq!(l.counts.preshader, 16);
    assert_eq!(
        l.size,
        Size::Direct {
            global: [24, 8, 1],
            local: [8, 4, 1]
        }
    );
    let grid = m.grid(&l).unwrap();
    assert_eq!(grid.groups(), [3, 2, 1]);
    assert_eq!(grid.threads_per_group(), 32);
    assert!(!grid.is_ragged());
    assert!(!grid.is_empty());
}

/// The global size is in threads (`agx_launch_grid`): a last group that
/// is not full is one more group, and the guard has work.
#[test]
fn a_ragged_global_size_rounds_the_groups_up() {
    let mut m = Memory::new();
    let mut s = Stream::new();
    // glDispatchCompute(3, 1, 1) with a last block of 5 of 8 threads.
    s.direct([21, 1, 1], [8, 1, 1]).barrier().terminate();
    m.at(BASE, &s.words);
    let grid = m.grid(&m.walk(BASE).unwrap()[0]).unwrap();
    assert_eq!(grid.groups(), [3, 1, 1]);
    assert!(grid.is_ragged());
}

/// Mode `Indirect global`: three words of group counts, read when the
/// launch runs, not when the stream is walked (GD10).
#[test]
fn an_indirect_global_launch_reads_group_counts_when_it_runs() {
    let mut m = Memory::new();
    let mut s = Stream::new();
    s.first_barrier()
        .indirect_global(WORDS, [16, 1, 1])
        .barrier()
        .terminate();
    m.at(BASE, &s.words);
    // The words are not there yet when the stream is walked.
    m.words(WORDS, &[0xffff_ffff; 3]);
    let launches = m.walk(BASE).unwrap();
    assert_eq!(
        launches[0].size,
        Size::IndirectGlobal {
            va: WORDS,
            local: [16, 1, 1]
        }
    );
    // A dispatch before it wrote them.
    m.words(WORDS, &[5, 2, 1]);
    let grid = m.grid(&launches[0]).unwrap();
    assert_eq!(grid.global, [80, 2, 1]);
    assert_eq!(grid.local, [16, 1, 1]);
    assert_eq!(grid.groups(), [5, 2, 1]);
    // A count of zero groups is no dispatch, not a refusal.
    m.words(WORDS, &[0, 2, 1]);
    assert!(m.grid(&launches[0]).unwrap().is_empty());
    // A count whose threads do not fit 32 bits is refused by name.
    m.words(WORDS, &[0x1000_0000, 1, 1]);
    let err = m.grid(&launches[0]).unwrap_err();
    assert!(err.contains("groups of 16 threads"), "{err}");
}

/// Mode `Indirect local`: six words, the global size in threads and the
/// local size (`poly/geometry.h`).
#[test]
fn an_indirect_local_launch_reads_both_sizes_when_it_runs() {
    let mut m = Memory::new();
    let mut s = Stream::new();
    s.indirect_local(WORDS + 0x40).barrier().terminate();
    m.at(BASE, &s.words);
    let launches = m.walk(BASE).unwrap();
    assert_eq!(launches[0].size, Size::IndirectLocal { va: WORDS + 0x40 });
    // A vertex shader as a kernel: 100 vertices by 3 instances, groups of
    // 64 (`agx_launch_gs_prerast`).
    m.words(WORDS + 0x40, &[100, 3, 1, 64, 1, 1]);
    let grid = m.grid(&launches[0]).unwrap();
    assert_eq!(grid.global, [100, 3, 1]);
    assert_eq!(grid.local, [64, 1, 1]);
    assert_eq!(grid.groups(), [2, 3, 1]);
    assert!(grid.is_ragged());
    // An indirect word that maps nothing is refused by name.
    let far = cdm::Launch {
        size: Size::IndirectLocal { va: BASE + 0x8000 },
        ..launches[0]
    };
    let err = m.grid(&far).unwrap_err();
    assert!(err.contains("the words of an indirect launch"), "{err}");
}

/// Several launches, each its own dispatch, in the order of the stream.
#[test]
fn launches_come_in_stream_order_with_their_modes() {
    let mut m = Memory::new();
    let mut s = Stream::new();
    s.first_barrier()
        .direct([1, 1, 1], [1, 1, 1])
        .barrier()
        .indirect_global(WORDS, [32, 1, 1])
        .barrier()
        .indirect_local(WORDS + 0x10)
        .barrier()
        .terminate();
    m.at(BASE, &s.words);
    let launches = m.walk(BASE).unwrap();
    let kinds: Vec<u8> = launches
        .iter()
        .map(|l| match l.size {
            Size::Direct { .. } => 0,
            Size::IndirectGlobal { .. } => 1,
            Size::IndirectLocal { .. } => 2,
        })
        .collect();
    assert_eq!(kinds, [0, 1, 2]);
    // Direct: 8 + 24 bytes, then a barrier of 4; indirect global: 8 + 8 +
    // 12, then 4.
    assert_eq!(launches[0].at, BASE + 4);
    assert_eq!(launches[1].at, BASE + 4 + 32 + 4);
    assert_eq!(launches[2].at, BASE + 4 + 32 + 4 + 28 + 4);
}

/// A stream with only the batch's barrier has no launch: the job has
/// nothing to run.
#[test]
fn a_stream_of_no_launch_walks_to_nothing() {
    let mut m = Memory::new();
    let mut s = Stream::new();
    s.first_barrier().terminate();
    m.at(BASE, &s.words);
    assert_eq!(m.walk(BASE).unwrap(), vec![]);
}

/// G382 (card #3002, GPU YC26), mark TR: the second word of a terminate is
/// not read. The value is our own.
#[test]
fn the_second_word_of_a_terminate_is_not_read() {
    let mut m = Memory::new();
    let mut s = Stream::new();
    s.terminate();
    s.words[4..8].copy_from_slice(&0xa5a5_a5a5u32.to_le_bytes());
    m.at(BASE, &s.words);
    assert_eq!(m.walk(BASE).unwrap(), vec![]);
}

/// Links that jump, call and return (mark D: the GL driver writes none).
#[test]
fn links_jump_call_and_return() {
    let mut m = Memory::new();
    let mut s = Stream::new();
    s.direct([1, 1, 1], [1, 1, 1])
        .link(BASE + 0x800, true)
        .direct([3, 1, 1], [1, 1, 1])
        .link(BASE + 0xc00, false);
    m.at(BASE, &s.words);
    let mut sub = Stream::new();
    sub.direct([2, 1, 1], [1, 1, 1]).ret();
    m.at(BASE + 0x800, &sub.words);
    let mut end = Stream::new();
    end.direct([4, 1, 1], [1, 1, 1]).terminate();
    m.at(BASE + 0xc00, &end.words);
    let order: Vec<u32> = m
        .walk(BASE)
        .unwrap()
        .iter()
        .map(|l| match l.size {
            Size::Direct { global, .. } => global[0],
            _ => 0,
        })
        .collect();
    assert_eq!(order, [1, 2, 3, 4]);
}

#[test]
fn what_mesa_does_not_write_is_refused_by_name() {
    let refused = |s: &Stream, what: &str| {
        let mut m = Memory::new();
        m.at(BASE, &s.words);
        let err = m.walk(BASE).unwrap_err();
        assert!(err.contains(what), "{err} does not name {what}");
    };
    let mut s = Stream::new();
    s.ret();
    refused(&s, "a CDM stream return at 0x100000000 with no call");
    let mut s = Stream::new();
    s.push(&pack("CDM Barrier", &[("Returns", 1)])).terminate();
    refused(&s, "with its Returns bit");
    let mut s = Stream::new();
    s.push(&(5u32 << 29).to_le_bytes());
    refused(&s, "a CDM block of type 5");
    // A bit no field covers: the word of G14X is not the M1's.
    let mut s = Stream::new();
    s.words01(mode::DIRECT);
    s.words[3] |= 0x01;
    refused(&s, "CDM Launch Word 0");
    // A mode with no name.
    let mut s = Stream::new();
    s.words01(mode::DIRECT);
    s.words[3] |= 0x18;
    refused(&s, "CDM Launch Word 0");
    // A terminate with another bit set in the word of its type.
    let mut s = Stream::new();
    s.terminate();
    s.words[0] = 1;
    refused(&s, "CDM Stream Terminate");
    // A stream that runs off its memory.
    let mut s = Stream::new();
    s.link(BASE + 0x8000, false);
    refused(&s, "a CDM block at 0x100008000");
}

#[test]
fn the_grid_limits_are_held() {
    let refused = |global: [u32; 3], local: [u32; 3], what: &str| {
        let mut m = Memory::new();
        let mut s = Stream::new();
        s.direct(global, local).terminate();
        m.at(BASE, &s.words);
        let err = m.walk(BASE).unwrap_err();
        assert!(err.contains(what), "{err} does not name {what}");
        assert!(err.contains("the launch at 0x100000000"), "{err}");
    };
    refused([1, 1, 1], [0, 1, 1], "a local size of [0, 1, 1]");
    refused([1, 1, 1], [32, 32, 2], "2048 threads, more than 1024");
    // GZ28y: past 2^32 groups of the launch; more than the host's on an
    // axis is taken, and runs in parts.
    refused(
        [u32::MAX, 2, 1],
        [1, 1, 1],
        "8589934590 thread groups ([4294967295, 2, 1]), more than 4294967296",
    );
    // Three axes whose product passes 64 bits (found by the fuzz body).
    refused([1, 1, 1], [u32::MAX, u32::MAX, u32::MAX], "more than 1024");
    // At the limits it is taken: 1024 threads, 65535 groups.
    let mut m = Memory::new();
    let mut s = Stream::new();
    s.direct([65535 * 1024, 1, 1], [1024, 1, 1]).terminate();
    m.at(BASE, &s.words);
    let grid = m.grid(&m.walk(BASE).unwrap()[0]).unwrap();
    assert_eq!(grid.groups(), [65535, 1, 1]);
    let mut s = Stream::new();
    s.direct([66264, 1, 1], [1, 1, 1]).terminate();
    m.at(BASE, &s.words);
    let grid = m.grid(&m.walk(BASE).unwrap()[0]).unwrap();
    assert_eq!(grid.groups(), [66264, 1, 1]);
    // A global size of zero is an empty grid, not a refusal.
    let mut s = Stream::new();
    s.direct([0, 4, 1], [1, 1, 1]).terminate();
    m.at(BASE, &s.words);
    assert!(m.grid(&m.walk(BASE).unwrap()[0]).unwrap().is_empty());
}

#[test]
fn the_walk_limits_are_held() {
    // Links with a return nested past the limit.
    let mut m = Memory::new();
    for n in 0..=cdm::MAX_DEPTH as u64 {
        let mut s = Stream::new();
        s.link(BASE + 0x100 * (n + 1), true);
        m.at(BASE + 0x100 * n, &s.words);
    }
    assert!(m.walk(BASE).unwrap_err().contains("nested deeper than 8"));
    // A loop of links is a stream of too many blocks.
    let mut m = Memory::new();
    let mut s = Stream::new();
    s.first_barrier().link(BASE, false);
    m.at(BASE, &s.words);
    assert!(m.walk(BASE).unwrap_err().contains("more than 65536 blocks"));
    // A loop through a launch is a stream of too many launches.
    let mut m = Memory::new();
    let mut s = Stream::new();
    s.direct([1, 1, 1], [1, 1, 1]).link(BASE, false);
    m.at(BASE, &s.words);
    assert!(
        m.walk(BASE)
            .unwrap_err()
            .contains("more than 16384 launches")
    );
}

/// The fuzz body takes the stream of each mode whole, and the merge bar's
/// fuzzing: a fixed count of mutated images, with no wall-clock limit.
#[test]
fn the_cdm_walk_takes_mutated_streams_without_a_panic() {
    use super::cdm_fuzzing;
    assert_eq!(cdm_fuzzing::BASE, BASE);
    let mut m = Memory::new();
    let mut s = Stream::new();
    s.first_barrier()
        .direct([24, 8, 1], [8, 4, 1])
        .barrier()
        .indirect_global(WORDS, [16, 1, 1])
        .barrier()
        .indirect_local(WORDS + 0x10)
        .barrier()
        .terminate();
    m.at(BASE, &s.words);
    m.words(WORDS, &[5, 2, 1]);
    m.words(WORDS + 0x10, &[100, 3, 1, 64, 1, 1]);
    let image = m.bytes[..0x1100].to_vec();
    assert_eq!(cdm_fuzzing::one(&image).map(|l| l.len()), Some(3));
    let stream = s.words.len() as u64;
    let mut state = 0x1781u64;
    let mut step = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let mut accepted = 0;
    for _ in 0..3000 {
        let mut input = image.clone();
        for _ in 0..(step() % 4) + 1 {
            let pick = step();
            let at = match pick % 4 {
                0 | 1 => (pick >> 8) % stream,
                2 => 0x1000 + (pick >> 8) % 0x40,
                _ => (pick >> 8) % input.len() as u64,
            } as usize
                & !3;
            let value = match step() % 4 {
                0 => 0,
                1 => u32::MAX,
                2 => 1 << (step() % 32),
                _ => step() as u32,
            };
            let at = at.min(input.len() - 4);
            input[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        if cdm_fuzzing::one(&input).is_some() {
            accepted += 1;
        }
        cdm_fuzzing::one(&input[..(step() as usize) % input.len()]);
    }
    assert!(accepted > 0);
}

/// The dispatcher of the tests: each dispatch and wait as a line, and at
/// the first wait three words written to guest memory, as a dispatch before
/// an indirect launch writes its group counts.
#[derive(Default)]
struct Recorder {
    events: Vec<String>,
    dispatches: Vec<super::compute::Dispatch>,
    at_wait: Option<(u64, [u32; 3])>,
    /// The formats the recorder binds no storage image of (GH10).
    unbound: Vec<ash::vk::Format>,
    /// GZ28v: the keys a probe of the recorder finds.
    probe_keys: Vec<u64>,
    /// Card #3180: the recorder builds kernels, and has not built any.
    builds: bool,
}

impl super::compute::Dispatcher for Recorder {
    fn lacks(&self, _: &super::compute::Dispatch) -> bool {
        self.builds
    }

    fn build(
        &mut self,
        _: &mut super::uat::UserVm,
        kernels: &[super::compute::Dispatch],
    ) -> Result<(), String> {
        let mut local: Vec<_> = kernels.iter().map(|d| d.grid.local).collect();
        local.sort_unstable();
        self.events.push(format!("build {local:?}"));
        Ok(())
    }

    fn dispatch(
        &mut self,
        _: &mut super::uat::UserVm,
        d: super::compute::Dispatch,
    ) -> Result<(), String> {
        self.events.push(format!(
            "dispatch {:#x} {:?} of {:?}",
            d.at,
            d.grid.groups(),
            d.grid.local
        ));
        self.dispatches.push(d);
        Ok(())
    }

    fn probe(
        &mut self,
        _: &mut super::uat::UserVm,
        d: super::compute::Dispatch,
    ) -> Result<Vec<u8>, String> {
        use vmlab_hv_agx::translate::{PROBE_BYTES, PROBE_SLOTS_AT};
        self.events.push(format!("probe {:#x}", d.at));
        self.dispatches.push(d);
        let mut b = vec![0u8; PROBE_BYTES as usize];
        for (i, k) in self.probe_keys.iter().enumerate() {
            let at = PROBE_SLOTS_AT as usize + 8 * i;
            b[at..at + 8].copy_from_slice(&k.to_le_bytes());
        }
        Ok(b)
    }

    fn wait(&mut self, users: &mut super::uat::UserVm) -> Result<(), String> {
        use vm_memory::{Bytes, GuestAddress};
        self.events.push("wait".into());
        if let Some((pa, words)) = self.at_wait.take() {
            let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
            users
                .memory()
                .write_slice(&bytes, GuestAddress(pa))
                .unwrap();
        }
        Ok(())
    }

    fn forget_images(&mut self) {
        self.events.push("forget".into());
    }

    fn binds_storage(&self, format: ash::vk::Format) -> bool {
        !self.unbound.contains(&format)
    }
}

/// A compute job at the renderer (GF31, GD8, GD9, GD10): the stream walked
/// through the job's context, each launch's grid and kernel read, the
/// kernel translated for its local size, and one dispatch per launch that
/// runs threads, in the order of the stream. An indirect launch's words are
/// read after a wait for the dispatches before it, and the job ends with a
/// wait. A stream with no thread to run dispatches nothing and waits for
/// nothing. A kernel or a stream that is refused fails by name.
#[test]
fn a_compute_job_dispatches_each_launch_in_order_and_waits_before_an_indirect_one() {
    use super::compute;
    use super::fuzzing::{self, Scene};
    use super::queue::{Job, pipe};
    use super::target::usc;
    use super::uat::{PAGE, UserVm};
    use vm_memory::{Bytes, GuestAddress};

    let scene = Scene::new();
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(fuzzing::user_phys(va)))
            .unwrap();
    };
    let stream = fuzzing::UVA + 2 * PAGE;
    let words = fuzzing::UVA + 3 * PAGE;
    let code = words + 0x100;
    let indirect = fuzzing::UVA + 4 * PAGE;
    // The kernel's word list (relative to the USC base, the context's
    // first page) and its code: a `stop`.
    let mut list = vec![usc::SHADER, 0];
    list.extend_from_slice(&((code - fuzzing::UVA) as u32).to_le_bytes());
    list.extend_from_slice(&[usc::REGISTERS, 0x01, 0, 0, usc::NO_PRESHADER, 0]);
    write(words, &list);
    write(code, &[0x88, 0x00]);
    let job = Job {
        pipe: pipe::COMPUTE,
        command: 0,
        vm_slot: fuzzing::VM_SLOT,
        stream,
        usc_base: fuzzing::UVA,
        attachments: Vec::new(),
        fragment: None,
        sampler_heap: 0,
        sampler_count: 0,
        layers: 1,
    };
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    users.bind(fuzzing::VM_SLOT).unwrap();
    let pipeline = pack("CDM Launch Word 1", &[("Pipeline", words - fuzzing::UVA)]);

    // Nothing but the batch's barrier: nothing to run.
    let mut s = Stream::new();
    s.first_barrier().terminate();
    write(stream, &s.words);
    let mut r = Recorder::default();
    compute::run(&job, &mut users, &mut r, &mut Default::default()).unwrap();
    assert!(r.events.is_empty(), "{:?}", r.events);

    // A launch of no threads, two direct launches, and an indirect one
    // whose words the first wait writes: before it they are zero, which is
    // no dispatch at all.
    let mut s = Stream::new();
    s.first_barrier().direct([0, 1, 1], [8, 1, 1]).barrier();
    let a = s.words.len();
    s.direct([24, 8, 1], [8, 4, 1]).barrier();
    let b = s.words.len();
    s.direct([20, 1, 1], [8, 1, 1]).barrier();
    let c = s.words.len();
    s.indirect_global(indirect, [4, 2, 1]).barrier().terminate();
    for at in [a, b, c] {
        s.words[at + 4..at + 8].copy_from_slice(&pipeline);
    }
    write(stream, &s.words);
    write(indirect, &[0u8; 12]);
    let launches = compute::launches(&job, &mut users).unwrap();
    assert_eq!(launches.len(), 4);
    let grid = compute::grid(&job, &mut users, &launches[1]).unwrap();
    let kernel = compute::kernel(
        &job,
        &mut users,
        &launches[1],
        grid,
        &mut Default::default(),
    )
    .unwrap();
    assert_eq!(kernel.list.shader, Some((code - fuzzing::UVA) as u32));
    assert!(kernel.program.preamble.is_none());
    let mut r = Recorder {
        at_wait: Some((fuzzing::user_phys(indirect), [3, 5, 1])),
        ..Recorder::default()
    };
    compute::run(&job, &mut users, &mut r, &mut Default::default()).unwrap();
    let at = |n: usize| stream + n as u64;
    assert_eq!(
        r.events,
        [
            format!("dispatch {:#x} [3, 2, 1] of [8, 4, 1]", at(a)),
            format!("dispatch {:#x} [3, 1, 1] of [8, 1, 1]", at(b)),
            "wait".to_string(),
            format!("dispatch {:#x} [3, 5, 1] of [4, 2, 1]", at(c)),
            "wait".to_string(),
        ]
    );
    // Each dispatch carries its kernel for its local size, the uniforms and
    // the global size in threads; a ragged one keeps its global size, which
    // the kernel's guard holds (GD10).
    let d = &r.dispatches[1];
    assert_eq!(d.grid.global, [20, 1, 1]);
    assert_eq!(&d.global_words()[..8], &20u64.to_le_bytes());
    assert!(d.uniforms.len() >= 16);
    assert_eq!(r.dispatches[2].grid.global, [12, 10, 1]);
    assert_ne!(r.dispatches[0].spirv, r.dispatches[1].spirv);
    assert_ne!(r.dispatches[1].spirv, r.dispatches[2].spirv);

    // Without a wait the indirect launch reads zero groups and dispatches
    // nothing: the words are read when the launch runs, not at the walk.
    write(indirect, &[0u8; 12]);
    let mut r = Recorder::default();
    compute::run(&job, &mut users, &mut r, &mut Default::default()).unwrap();
    assert_eq!(r.events.len(), 3, "{:?}", r.events);
    assert_eq!(r.events[2], "wait");

    // A kernel whose word list maps nothing is refused by name.
    let far = Job {
        usc_base: fuzzing::UVA + 0x100_0000,
        ..job.clone()
    };
    let err = compute::run(
        &far,
        &mut users,
        &mut Recorder::default(),
        &mut Default::default(),
    )
    .unwrap_err();
    assert!(err.contains("the kernel of the launch at"), "{err}");

    // A kernel whose words name textures that it neither samples nor
    // writes binds no image (GZ16).
    let mut textured = vec![usc::TEXTURE];
    textured.extend_from_slice(&[0u8; 7]);
    textured.extend_from_slice(&list);
    write(words, &textured);
    let mut r = Recorder::default();
    compute::run(&job, &mut users, &mut r, &mut Default::default()).unwrap();
    assert!(
        r.dispatches
            .iter()
            .all(|d| d.images.is_empty() && !d.stores)
    );
    write(words, &list);

    // GZ15: a `USC Shared` word of the Vertex/compute layout gives the
    // kernel its bytes of local memory, 0 counting 65,536 (GF22); without
    // its flag the kernel has none. GZ18c: the 32x32 imageblock layout of
    // Mesa's compute blit is a block of the host's work group memory, 16
    // bytes a texel (`u32::MAX` below); another imageblock layout is
    // refused.
    for (word, bytes) in [
        ([usc::SHARED, 0x01 | (0x24 << 2), 0, 0x11], Some(0x1100)),
        ([usc::SHARED, 0x01 | (0x24 << 2), 0, 0], Some(65536)),
        ([usc::SHARED, 0x24 << 2, 0, 0x11], Some(0)),
        ([usc::SHARED, 0x01 | (0x2f << 2), 0, 0x11], Some(u32::MAX)),
        ([usc::SHARED, 0x01 | (0x2b << 2), 0, 0x11], None),
    ] {
        let mut shared = word.to_vec();
        shared.extend_from_slice(&list);
        write(words, &shared);
        let mut r = Recorder::default();
        match (
            compute::run(&job, &mut users, &mut r, &mut Default::default()),
            bytes,
        ) {
            (Ok(()), Some(b)) => {
                assert!(!r.dispatches.is_empty());
                assert!(r.dispatches.iter().all(|d| {
                    let block = 16 * 32 * 32;
                    d.local_bytes == if b == u32::MAX { block } else { b }
                }));
            }
            (Err(e), None) => assert!(e.contains("not the Vertex/compute"), "{e}"),
            (got, want) => panic!("{word:x?}: {got:?}, want {want:?}"),
        }
    }
    write(words, &list);

    // A stream the walk refuses names the stream.
    write(stream, &pack("CDM Stream Return", &[]));
    let err = compute::run(
        &job,
        &mut users,
        &mut Recorder::default(),
        &mut Default::default(),
    )
    .unwrap_err();
    assert!(
        err.contains(&format!("the CDM stream at {stream:#x}")),
        "{err}"
    );
}

/// Card #3180: the first launch whose kernel the device lacks has the kernels
/// of the later launches built with its own, each once and only one time in
/// the job. A launch that cannot be read or translated yet, here one whose
/// word list names no shader, is left out, and refuses in its turn, after
/// the launches before it.
#[test]
fn the_new_kernels_of_a_job_are_built_at_its_first_launch() {
    use super::compute;
    use super::fuzzing::{self, Scene};
    use super::queue::{Job, pipe};
    use super::target::usc;
    use super::uat::{PAGE, UserVm};
    use vm_memory::{Bytes, GuestAddress};

    let scene = Scene::new();
    let write = |va: u64, bytes: &[u8]| {
        let at = GuestAddress(fuzzing::user_phys(va));
        scene.memory.write_slice(bytes, at).unwrap();
    };
    let stream = fuzzing::UVA + 2 * PAGE;
    let words = fuzzing::UVA + 3 * PAGE;
    let no_shader = words + 0x80;
    let code = words + 0x100;
    let mut list = vec![usc::SHADER, 0];
    list.extend_from_slice(&((code - fuzzing::UVA) as u32).to_le_bytes());
    list.extend_from_slice(&[usc::REGISTERS, 0x01, 0, 0, usc::NO_PRESHADER, 0]);
    write(words, &list);
    write(no_shader, &[usc::NO_PRESHADER, 0]);
    write(code, &[0x88, 0x00]); // stop
    let mut s = Stream::new();
    s.first_barrier();
    for (local, words) in [
        (8, words),
        (4, words),
        (8, words),
        (2, words),
        (16, no_shader),
        (1, words),
    ] {
        let a = s.words.len();
        s.direct([16, 1, 1], [local, 1, 1]).barrier();
        let pipeline = pack("CDM Launch Word 1", &[("Pipeline", words - fuzzing::UVA)]);
        s.words[a + 4..a + 8].copy_from_slice(&pipeline);
    }
    s.terminate();
    write(stream, &s.words);
    let job = Job {
        pipe: pipe::COMPUTE,
        command: 0,
        vm_slot: fuzzing::VM_SLOT,
        stream,
        usc_base: fuzzing::UVA,
        attachments: Vec::new(),
        fragment: None,
        sampler_heap: 0,
        sampler_count: 0,
        layers: 1,
    };
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    users.bind(fuzzing::VM_SLOT).unwrap();
    let mut r = Recorder {
        builds: true,
        ..Recorder::default()
    };
    let mut cache = compute::KernelCache::default();
    compute::run(&job, &mut users, &mut r, &mut cache).unwrap_err();
    let built = "build [[1, 1, 1], [2, 1, 1], [4, 1, 1], [8, 1, 1], [8, 1, 1]]";
    assert_eq!(r.events[0], built);
    let after: Vec<_> = r.events[1..].iter().map(|e| &e[..8]).collect();
    assert_eq!(after, ["dispatch"; 4]);
    // G3120: the three sizes after the first were translated at the same time,
    // to the modules that each launch on its own gets.
    let counts = cache.counts();
    assert_eq!((counts.misses, counts.beside), (4, 3));
    let mut alone = (Recorder::default(), compute::KernelCache::default());
    compute::run(&job, &mut users, &mut alone.0, &mut alone.1).unwrap_err();
    assert_eq!(alone.1.counts().beside, 0);
    let modules = |r: &Recorder| -> Vec<_> {
        let of = r.dispatches.iter();
        of.map(|d| (d.grid.local, d.spirv.clone())).collect()
    };
    assert_eq!(modules(&r), modules(&alone.0));
}

/// GZ19b (F3 of `GZ19-REPORT.md`): a kernel translated once is taken from
/// the cache of translated kernels at the next job of the same code and
/// bindings, and gives the same dispatch, its program not decoded again.
/// New code at the same address, the same code at another address,
/// another local size and another binding of its USC words (the bytes of
/// local memory) each miss the cache and are translated again; new bytes
/// at an address are decoded again.
#[test]
fn a_translated_kernel_is_taken_from_the_cache_only_for_the_same_code_and_bindings() {
    use super::compute::{self, KernelCache, KernelCounts};
    use super::fuzzing::{self, Scene};
    use super::queue::{Job, pipe};
    use super::target::usc;
    use super::uat::{PAGE, UserVm};
    use vm_memory::{Bytes, GuestAddress};

    let scene = Scene::new();
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(fuzzing::user_phys(va)))
            .unwrap();
    };
    let stream = fuzzing::UVA + 2 * PAGE;
    let words = fuzzing::UVA + 3 * PAGE;
    let code = words + 0x100;
    // Another page: the bytes kept of the code run to the end of its page.
    let other = fuzzing::UVA + 4 * PAGE + 0x100;
    let list = |at: u64| {
        let mut list = vec![usc::SHADER, 0];
        list.extend_from_slice(&((at - fuzzing::UVA) as u32).to_le_bytes());
        list.extend_from_slice(&[usc::REGISTERS, 0x01, 0, 0, usc::NO_PRESHADER, 0]);
        list
    };
    let stop = [0x88, 0x00];
    // A move and then `stop`: other code of the same length class.
    let moved = [0x7e, 0x01, 0x84, 0x09, 0x80, 0x00, 0x88, 0x00];
    write(words, &list(code));
    write(code, &stop);
    let job = Job {
        pipe: pipe::COMPUTE,
        command: 0,
        vm_slot: fuzzing::VM_SLOT,
        stream,
        usc_base: fuzzing::UVA,
        attachments: Vec::new(),
        fragment: None,
        sampler_heap: 0,
        sampler_count: 0,
        layers: 1,
    };
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    users.bind(fuzzing::VM_SLOT).unwrap();
    let pipeline = pack("CDM Launch Word 1", &[("Pipeline", words - fuzzing::UVA)]);
    let launch = |local: [u32; 3]| {
        let mut s = Stream::new();
        s.first_barrier();
        let a = s.words.len();
        s.direct([16, 1, 1], local).barrier().terminate();
        s.words[a + 4..a + 8].copy_from_slice(&pipeline);
        write(stream, &s.words);
    };
    launch([8, 1, 1]);
    let mut cache = KernelCache::default();
    let run = |users: &mut UserVm, cache: &mut KernelCache| {
        let mut r = Recorder::default();
        compute::run(&job, users, &mut r, cache).unwrap();
        assert_eq!(r.dispatches.len(), 1, "{:?}", r.events);
        r.dispatches.remove(0)
    };
    let counts = |hits, misses, decoded| KernelCounts {
        hits,
        misses,
        beside: 0,
        decoded,
    };

    // The first job translates; the second takes the same dispatch from
    // the cache.
    let first = run(&mut users, &mut cache);
    assert_eq!(cache.counts(), counts(0, 1, 1));
    assert_eq!(cache.len(), 1);
    let again = run(&mut users, &mut cache);
    assert_eq!(cache.counts(), counts(1, 1, 1));
    assert_eq!(again, first);

    // New code at the same address is decoded again and misses, and is a
    // translation of its own; the old code back at that address is decoded
    // again and hits the entry of its program.
    write(code, &moved);
    let changed = run(&mut users, &mut cache);
    assert_eq!(cache.counts(), counts(1, 2, 2));
    assert_ne!(changed.spirv, first.spirv);
    assert_eq!(run(&mut users, &mut cache), changed);
    assert_eq!(cache.counts(), counts(2, 2, 2));
    write(code, &stop);
    assert_eq!(run(&mut users, &mut cache), first);
    assert_eq!(cache.counts(), counts(3, 2, 3));

    // The same code at another address misses.
    write(other, &stop);
    write(words, &list(other));
    assert_eq!(run(&mut users, &mut cache).spirv, first.spirv);
    assert_eq!(cache.counts(), counts(3, 3, 4));
    write(words, &list(code));

    // Another local size is another binding: a miss and another module.
    launch([4, 1, 1]);
    let narrow = run(&mut users, &mut cache);
    assert_eq!(cache.counts(), counts(3, 4, 4));
    assert_ne!(narrow.spirv, first.spirv);
    launch([8, 1, 1]);

    // A `USC Shared` word that gives the kernel local memory changes its
    // bindings and not its code: a miss.
    let mut shared = vec![usc::SHARED, 0x01 | (0x24 << 2), 0, 0x11];
    shared.extend_from_slice(&list(code));
    write(words, &shared);
    let local = run(&mut users, &mut cache);
    assert_eq!(cache.counts(), counts(3, 5, 4));
    assert_eq!(local.local_bytes, 0x1100);
    assert_eq!(cache.len(), 5);

    // A reset drops every translation.
    cache.clear();
    assert!(cache.is_empty());
    run(&mut users, &mut cache);
    assert_eq!(cache.counts(), counts(3, 6, 5));
}

/// GZ19b, GR8: the cache of translated kernels keeps at most
/// `MAX_CACHED_KERNELS` translations; the one past it drops the rest.
#[test]
fn the_cache_of_translated_kernels_starts_again_past_its_limit() {
    use super::compute::{KernelCache, MAX_CACHED_KERNELS};
    use std::sync::Arc;
    use vmlab_hv_agx::program::{Program, decode_part};
    use vmlab_hv_agx::translate::Bindings;

    let program = Program {
        preamble: None,
        main: decode_part(&[0x88, 0x00], "main").unwrap(),
    };
    let program = Arc::new(super::prepared::Prepared::from(program));
    let mut cache = KernelCache::default();
    let bindings = |n: usize| Bindings {
        local_size: [n as u32 + 1, 1, 1],
        ..Bindings::default()
    };
    for n in 0..MAX_CACHED_KERNELS {
        cache
            .translate((0x1000, None), &program, &bindings(n))
            .unwrap();
    }
    assert_eq!(cache.len(), MAX_CACHED_KERNELS);
    cache
        .translate((0x1000, None), &program, &bindings(0))
        .unwrap();
    assert_eq!(cache.counts().hits, 1);
    cache
        .translate((0x1000, None), &program, &bindings(MAX_CACHED_KERNELS))
        .unwrap();
    assert_eq!(cache.len(), 1);
    cache
        .translate((0x1000, None), &program, &bindings(0))
        .unwrap();
    assert_eq!(cache.counts().hits, 1);
    assert_eq!(cache.len(), 2);
}

/// The code of the kernel `name` of the image corpus (GZ16,
/// `vmlab-hv-agx/tests/corpus/img.jsonl`): its bytes and its main offset.
pub(super) fn img_program(name: &str) -> (Vec<u8>, u64) {
    corpus_program("img.jsonl", name)
}

/// The code of the kernel `name` of the corpus `file` of
/// `vmlab-hv-agx/tests/corpus`: its bytes and its main offset.
fn corpus_program(file: &str, name: &str) -> (Vec<u8>, u64) {
    let path = format!(
        "{}/../vmlab-hv-agx/tests/corpus/{file}",
        env!("CARGO_MANIFEST_DIR")
    );
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let p: serde_json::Value = serde_json::from_str(line).unwrap();
        if p["name"] == name {
            assert_eq!(p["has_preamble"], false, "{name}");
            let code = p["code"].as_str().unwrap();
            let code = (0..code.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&code[i..i + 2], 16).unwrap())
                .collect();
            return (code, p["main_offset"].as_u64().unwrap());
        }
    }
    panic!("no {name} in the corpus {file}");
}

/// The images of a kernel (GZ16, GD14), as Mesa's GL driver binds image
/// `n`: its texture descriptor at state slot `2n` and its PBE descriptor at
/// `2n + 1`. A kernel that loads and stores one image (`read_write`)
/// binds one storage image, written, which its load reads; a kernel that
/// loads one image and stores another (`load_store`) binds both, the
/// loaded one not written; a kernel without a `store` says so. An sRGB
/// image, which no host storage image holds (GH10), and one of a format
/// the device does not bind, are stored by address (GZ16c); a format the
/// shader does not convert either is refused by name.
#[test]
fn the_images_of_a_kernel_are_its_pbe_and_texture_descriptors() {
    use super::compute;
    use super::fuzzing::{self, Scene};
    use super::image::{WrittenImage, encode_pbe};
    use super::miptree::{Element, Shape, Tiling};
    use super::queue::{Job, pipe};
    use super::target::usc;
    use super::texture::{Dimension, Texture, encode_texture};
    use super::uat::{PAGE, UserVm};
    use vm_memory::{Bytes, GuestAddress};

    let scene = Scene::new();
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(fuzzing::user_phys(va)))
            .unwrap();
    };
    let stream = fuzzing::UVA + 2 * PAGE;
    let words = fuzzing::UVA + 3 * PAGE;
    let code = words + 0x100;
    let heap = fuzzing::UVA + 4 * PAGE;
    let image_va = fuzzing::UVA + 5 * PAGE;
    let job = Job {
        pipe: pipe::COMPUTE,
        command: 0,
        vm_slot: fuzzing::VM_SLOT,
        stream,
        usc_base: fuzzing::UVA,
        attachments: Vec::new(),
        fragment: None,
        sampler_heap: 0,
        sampler_count: 0,
        layers: 1,
    };
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    users.bind(fuzzing::VM_SLOT).unwrap();
    let mut s = Stream::new();
    s.first_barrier();
    let a = s.words.len();
    s.direct([16, 8, 1], [8, 8, 1]).barrier().terminate();
    s.words[a + 4..a + 8].copy_from_slice(&pack(
        "CDM Launch Word 1",
        &[("Pipeline", words - fuzzing::UVA)],
    ));
    write(stream, &s.words);

    let shape = |bytes| Shape {
        tiling: Tiling::Gpu,
        element: Element::pixel(bytes),
        width: 16,
        height: 16,
        layers: 1,
        mipmapped: false,
        mipmapped_z: false,
        min_levels: 0,
        stride_levels: 0,
        linear_stride: 0,
        linear_layer_stride: 0,
        page_aligned_layers: false,
        compressed: false,
        samples: 1,
    };
    let pbe = |channels, kind, bytes, address, srgb| {
        encode_pbe(&WrittenImage {
            dimension: Dimension::D2,
            channels,
            kind,
            swizzle: [0, 1, 2, 3],
            srgb,
            level: 0,
            address,
            shape: shape(bytes),
        })
    };
    let tex = |channels, kind, bytes, address| {
        encode_texture(&Texture {
            dimension: Dimension::D2,
            channels,
            kind,
            swizzle: [0, 1, 2, 3],
            srgb: false,
            first_level: 0,
            last_level: 0,
            address,
            acceleration: None,
            sparse: false,
            shape: shape(bytes),
        })
    };
    // The word list: the shader, a texture word of four slots at `heap`.
    let kernel = |name: &str, descriptors: &[Vec<u8>]| {
        let (bytes, main) = img_program(name);
        let mut list = vec![usc::SHADER, 0];
        list.extend_from_slice(&((code + main - fuzzing::UVA) as u32).to_le_bytes());
        list.extend_from_slice(&super::target::encode_texture_word(
            0,
            descriptors.len() as u32,
            heap,
        ));
        list.extend_from_slice(&[usc::REGISTERS, 0x01, 0, 0, usc::NO_PRESHADER, 0]);
        write(words, &list);
        write(code, &bytes);
        write(heap, &descriptors.concat());
    };

    // read_write: rgba32f image 0, both descriptors at one address.
    kernel(
        "read_write",
        &[
            tex(0x38, 4, 16, image_va),
            pbe(0x38, 4, 16, image_va, false),
        ],
    );
    let mut r = Recorder::default();
    compute::run(&job, &mut users, &mut r, &mut Default::default()).unwrap();
    let d = &r.dispatches[0];
    assert_eq!(d.images.len(), 1, "{:?}", d.images);
    assert_eq!((d.images[0].slot, d.images[0].written), (1, true));
    assert_eq!(d.images[0].image.address, image_va);
    assert!(!d.stores);

    // load_store: r32ui image 0 loaded, rgba32ui image 1 stored.
    let other = image_va + 4 * PAGE;
    kernel(
        "load_store",
        &[
            tex(0x21, 2, 4, image_va),
            pbe(0x21, 2, 4, image_va, false),
            tex(0x38, 2, 16, other),
            pbe(0x38, 2, 16, other, false),
        ],
    );
    let mut r = Recorder::default();
    compute::run(&job, &mut users, &mut r, &mut Default::default()).unwrap();
    let mut got: Vec<(u32, bool, u64)> = r.dispatches[0]
        .images
        .iter()
        .map(|u| (u.slot, u.written, u.image.address))
        .collect();
    got.sort();
    assert_eq!(got, [(0, false, image_va), (3, true, other)]);

    // GZ16c: an sRGB image, which no host storage image holds, is stored
    // by address: no storage image, the launch alone between two waits.
    kernel(
        "store_2d_rgba8",
        &[tex(0x28, 0, 4, image_va), pbe(0x28, 0, 4, image_va, true)],
    );
    let mut r = Recorder::default();
    compute::run(&job, &mut users, &mut r, &mut Default::default()).unwrap();
    let d = &r.dispatches[0];
    assert!(d.images.is_empty(), "{:?}", d.images);
    assert!(d.by_address && d.stores);
    assert_eq!(r.events.len(), 4, "{:?}", r.events);
    assert_eq!(
        (&r.events[0][..], &r.events[2..]),
        ("forget", &["wait".to_string(), "forget".to_string()][..])
    );

    // G3020 (card #3707): the same kernel with its image at another address is
    // the same module, taken from the cache; the uniform buffer has the place.
    let mut cache = compute::KernelCache::default();
    let mut at = |va: u64| {
        let descriptors = [tex(0x28, 0, 4, va), pbe(0x28, 0, 4, va, true)];
        kernel("store_2d_rgba8", &descriptors);
        let mut r = Recorder::default();
        compute::run(&job, &mut users, &mut r, &mut cache).unwrap();
        r.dispatches.remove(0)
    };
    let (here, there) = (at(image_va), at(other));
    assert_eq!(here.spirv, there.spirv);
    assert_ne!(here.uniforms, there.uniforms);
    let compute::KernelCounts { hits, misses, .. } = cache.counts();
    assert_eq!((hits, misses), (1, 1));

    // So is an image of a format the device binds no storage image of.
    kernel(
        "store_2d_rgba8",
        &[tex(0x28, 0, 4, image_va), pbe(0x28, 0, 4, image_va, false)],
    );
    let mut r = Recorder {
        unbound: vec![ash::vk::Format::R8G8B8A8_UNORM],
        ..Recorder::default()
    };
    compute::run(&job, &mut users, &mut r, &mut Default::default()).unwrap();
    assert!(r.dispatches[0].images.is_empty() && r.dispatches[0].by_address);

    // G441 (card #3018): so is one that the kernel stores into rounding
    // toward zero, bit 53 of its `imgw` (G101).
    kernel(
        "store_2d_rgba8",
        &[tex(0x28, 0, 4, image_va), pbe(0x28, 0, 4, image_va, false)],
    );
    let run = || {
        let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
        users.bind(fuzzing::VM_SLOT).unwrap();
        let mut r = Recorder::default();
        compute::run(&job, &mut users, &mut r, &mut Default::default()).unwrap();
        (r.dispatches[0].by_address, r.dispatches[0].images.len())
    };
    assert_eq!(run(), (false, 1));
    let (mut bytes, main) = img_program("store_2d_rgba8");
    let imgw = vmlab_hv_agx::program::decode_part(&bytes[main as usize..], "main")
        .unwrap()
        .into_iter()
        .find(|i| i.op == vmlab_hv_agx::isa::Op::Imgw)
        .unwrap();
    // The form of 8 bytes, bit 15, which has a bit 53.
    let at = main as usize + imgw.offset;
    bytes[at + 1] |= 0x80;
    bytes.splice(at + 6..at + 6, [1 << 5, 0]);
    write(code, &bytes);
    assert_eq!(run(), (true, 0));

    // A format that neither way holds is refused by name and slot: the
    // 16-bit packed channels with a one-bit alpha as unsigned integers.
    kernel(
        "store_2d_rgba8",
        &[tex(0x0d, 2, 2, image_va), pbe(0x0d, 2, 2, image_va, false)],
    );
    let err = compute::run(
        &job,
        &mut users,
        &mut Recorder::default(),
        &mut Default::default(),
    )
    .unwrap_err();
    assert!(
        err.contains("does not convert") && err.contains("slot 1"),
        "{err}"
    );
}

/// GZ28b: a kernel that loads and writes a compressed image, as the copy
/// kernels of Mesa's Vulkan driver do, has it decompressed in guest memory
/// before its launch: the job forgets its host copies, a solid tile is
/// filled with its colour and every tile of the view's level is marked
/// uncompressed, and the kernel reaches the image as one that is not
/// compressed. GZ28j (F10): a tile whose metadata is neither plain nor
/// solid is memory the image never wrote; its texels are kept, it is
/// marked uncompressed and the job runs, and so is a solid tile whose
/// copies differ (GZ33j).
#[test]
fn a_kernel_that_writes_a_compressed_image_has_it_decompressed_before_its_launch() {
    kernel_on_compressed_image(|tree, _| {
        let span = tree.size;
        assert!(span <= super::uat::PAGE);
        super::fuzzing::UVA + 5 * super::uat::PAGE
    });
}

/// GZ28j (F9, N3): the image's page-aligned layer ends a page past its
/// address, but its one level ends half way: an image placed so that
/// its level ends at the last mapped page is decompressed and dispatched,
/// its span read and written up to the level's last texel and no further.
#[test]
fn a_compressed_image_whose_level_ends_at_the_last_mapped_page_is_decompressed() {
    kernel_on_compressed_image(|tree, padded| {
        assert!(tree.size < padded, "{} of {padded}", tree.size);
        super::fuzzing::UVA + super::fuzzing::USER_PAGES * super::uat::PAGE - tree.size
    });
}

/// The scene of the two tests above: the image at the address `place`
/// gives for its span (the layout through its level) and its padded size.
fn kernel_on_compressed_image(place: impl Fn(&super::miptree::Miptree, u64) -> u64) {
    use super::compute;
    use super::fuzzing::{self, Scene};
    use super::image::{Compressed, WrittenImage, encode_compressed_pbe};
    use super::miptree::{self, Element, Shape, Tiling};
    use super::queue::{Job, pipe};
    use super::target::{solid_tile_word, usc};
    use super::texture::{Dimension, Texture, encode_texture};
    use super::uat::{PAGE, UserVm};
    use vm_memory::{Bytes, GuestAddress};

    let scene = Scene::new();
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(fuzzing::user_phys(va)))
            .unwrap();
    };
    let read = |va: u64, n: usize| {
        let mut out = vec![0u8; n];
        scene
            .memory
            .read_slice(&mut out, GuestAddress(fuzzing::user_phys(va)))
            .unwrap();
        out
    };
    let stream = fuzzing::UVA + 2 * PAGE;
    let words = fuzzing::UVA + 3 * PAGE;
    let code = words + 0x100;
    let heap = fuzzing::UVA + 4 * PAGE;
    let meta_va = fuzzing::UVA + 6 * PAGE;
    let job = Job {
        pipe: pipe::COMPUTE,
        command: 0,
        vm_slot: fuzzing::VM_SLOT,
        stream,
        usc_base: fuzzing::UVA,
        attachments: Vec::new(),
        fragment: None,
        sampler_heap: 0,
        sampler_count: 0,
        layers: 1,
    };
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    users.bind(fuzzing::VM_SLOT).unwrap();
    let mut s = Stream::new();
    s.first_barrier();
    let a = s.words.len();
    s.direct([32, 16, 1], [8, 8, 1]).barrier().terminate();
    s.words[a + 4..a + 8].copy_from_slice(&pack(
        "CDM Launch Word 1",
        &[("Pipeline", words - fuzzing::UVA)],
    ));
    write(stream, &s.words);

    // An rgba32f image of 32 by 16: two 16 by 16 tiles of metadata.
    let shape = Shape {
        tiling: Tiling::Gpu,
        element: Element::pixel(16),
        width: 32,
        height: 16,
        layers: 1,
        mipmapped: false,
        mipmapped_z: false,
        min_levels: 0,
        stride_levels: 0,
        linear_stride: 0,
        linear_layer_stride: 0,
        // As the PBE of an image of Mesa's Vulkan driver names it: the
        // layer a page, half of it past the level.
        page_aligned_layers: true,
        compressed: false,
        samples: 1,
    };
    let padded = Compressed {
        image: WrittenImage {
            dimension: Dimension::D2,
            channels: 0x38,
            kind: 4,
            swizzle: [0, 1, 2, 3],
            srgb: false,
            level: 0,
            address: 0,
            shape,
        },
        meta: meta_va,
    }
    .tree()
    .unwrap();
    let span = padded.through_level(0);
    let image_va = place(&span, padded.size);
    let image = WrittenImage {
        dimension: Dimension::D2,
        channels: 0x38,
        kind: 4,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        level: 0,
        address: image_va,
        shape,
    };
    let c = Compressed {
        image,
        meta: meta_va,
    };
    let tree = c.tree().unwrap().through_level(0);
    assert_eq!(tree, span);
    assert!(tree.metadata.as_ref().unwrap().size <= PAGE);
    let tex = encode_texture(&Texture {
        dimension: Dimension::D2,
        channels: 0x38,
        kind: 4,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        first_level: 0,
        last_level: 0,
        address: image_va,
        acceleration: Some(meta_va),
        sparse: false,
        shape: Shape {
            compressed: true,
            ..shape
        },
    });
    let (bytes, main) = img_program("read_write");
    let mut list = vec![usc::SHADER, 0];
    list.extend_from_slice(&((code + main - fuzzing::UVA) as u32).to_le_bytes());
    list.extend_from_slice(&super::target::encode_texture_word(0, 2, heap));
    list.extend_from_slice(&[usc::REGISTERS, 0x01, 0, 0, usc::NO_PRESHADER, 0]);
    write(words, &list);
    write(code, &bytes);
    write(heap, &[tex, encode_compressed_pbe(&c)].concat());

    // Tile (0, 0) solid, its colour eight times at its start; tile (1, 0)
    // fresh, its texels kept.
    let colour: Vec<u8> = [1.0f32, 0.5, 0.25, 1.0]
        .iter()
        .flat_map(|f| f.to_le_bytes())
        .collect();
    let mut texels: Vec<u8> = (0..tree.size).map(|i| (i * 7 % 251) as u8).collect();
    texels[..8 * 16].copy_from_slice(&colour.repeat(8));
    write(image_va, &texels);
    let meta_size = tree.metadata.as_ref().unwrap().size as usize;
    let mut meta = vec![0u8; meta_size];
    let at = tree.metadata_offset(0, 0, 0, 0).unwrap() as usize;
    meta[at..at + 8].copy_from_slice(&solid_tile_word(16).unwrap().to_le_bytes());
    write(meta_va, &meta);

    let mut r = Recorder::default();
    compute::run(&job, &mut users, &mut r, &mut Default::default()).unwrap();
    assert_eq!(r.events.len(), 3, "{:?}", r.events);
    assert_eq!(r.events[0], "forget");
    assert!(r.events[1].starts_with("dispatch"), "{:?}", r.events);
    assert_eq!(r.events[2], "wait");
    let d = &r.dispatches[0];
    assert_eq!(d.decompress.len(), 2, "{:?}", d.decompress);
    assert!(
        d.decompress
            .iter()
            .all(|x| x.meta == meta_va && x.image.address == image_va)
    );
    assert_eq!(d.images.len(), 1, "{:?}", d.images);
    assert!(d.images[0].written && !d.images[0].image.shape.compressed);
    let got = read(image_va, tree.size as usize);
    for y in 0..16 {
        for x in 0..32 {
            let at = tree.offset(0, 0, x, y) as usize;
            let want = if x < 16 {
                &colour[..]
            } else {
                &texels[at..at + 16]
            };
            assert_eq!(&got[at..at + 16], want, "texel ({x}, {y})");
        }
    }
    let plain = miptree::uncompressed_tile_word(16).unwrap().to_le_bytes();
    let got = read(meta_va, meta_size);
    for tx in 0..2 {
        let at = tree.metadata_offset(0, 0, tx, 0).unwrap() as usize;
        assert_eq!(got[at..at + 8], plain, "tile ({tx}, 0)");
    }

    // F10: a tile in neither mode is undefined texels, kept and marked.
    let at = tree.metadata_offset(0, 0, 1, 0).unwrap() as usize;
    let mut meta = got;
    meta[at..at + 8].copy_from_slice(&0x1111_2222_3333_4444u64.to_le_bytes());
    write(meta_va, &meta);
    let before = read(image_va, tree.size as usize);
    let mut r = Recorder::default();
    compute::run(&job, &mut users, &mut r, &mut Default::default()).unwrap();
    assert_eq!(r.dispatches.len(), 1, "{:?}", r.events);
    assert!(
        read(image_va, tree.size as usize) == before,
        "the texels kept"
    );
    assert_eq!(read(meta_va, meta_size)[at..at + 8], plain, "tile (1, 0)");

    // GZ33j (C7 of GZ33c): a solid tile whose copies differ is memory the
    // image never wrote, its texels kept and the tile marked, and the job
    // runs.
    let mut meta = read(meta_va, meta_size);
    let first = tree.metadata_offset(0, 0, 0, 0).unwrap() as usize;
    meta[first..first + 8].copy_from_slice(&solid_tile_word(16).unwrap().to_le_bytes());
    write(meta_va, &meta);
    write(image_va + 16, &[0xee; 16]);
    let before = read(image_va, tree.size as usize);
    let mut r = Recorder::default();
    compute::run(&job, &mut users, &mut r, &mut Default::default()).unwrap();
    assert_eq!(r.dispatches.len(), 1, "{:?}", r.events);
    assert!(
        read(image_va, tree.size as usize) == before,
        "the texels kept"
    );
    assert_eq!(
        read(meta_va, meta_size)[first..first + 8],
        plain,
        "tile (0, 0)"
    );
}

/// GD14's check follows a kernel that writes device memory by a global
/// atomic and by nothing else, as it follows one with a `store`: Mesa's
/// `atomic_noreturn` (`vmlab-hv-agx/tests/corpus/cs.jsonl`) holds an
/// `atomic` and no `store`, and its dispatch says it writes.
#[test]
fn a_kernel_whose_only_write_is_an_atomic_is_checked_as_one_that_stores() {
    use super::compute;
    use super::fuzzing::{self, Scene};
    use super::queue::{Job, pipe};
    use super::target::usc;
    use super::uat::{PAGE, UserVm};
    use vm_memory::{Bytes, GuestAddress};
    use vmlab_hv_agx::isa::Op;

    let scene = Scene::new();
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(fuzzing::user_phys(va)))
            .unwrap();
    };
    let stream = fuzzing::UVA + 2 * PAGE;
    let words = fuzzing::UVA + 3 * PAGE;
    let code = words + 0x100;
    let (bytes, main) = corpus_program("cs.jsonl", "atomic_noreturn");
    let program = vmlab_hv_agx::program::from_parts(&bytes[main as usize..], None).unwrap();
    assert!(program.main.iter().any(|i| i.op == Op::Atomic));
    assert!(!program.main.iter().any(|i| i.op == Op::Store));
    let mut list = vec![usc::SHADER, 0];
    list.extend_from_slice(&((code + main - fuzzing::UVA) as u32).to_le_bytes());
    list.extend_from_slice(&[usc::REGISTERS, 0x01, 0, 0, usc::NO_PRESHADER, 0]);
    write(words, &list);
    write(code, &bytes);
    let job = Job {
        pipe: pipe::COMPUTE,
        command: 0,
        vm_slot: fuzzing::VM_SLOT,
        stream,
        usc_base: fuzzing::UVA,
        attachments: Vec::new(),
        fragment: None,
        sampler_heap: 0,
        sampler_count: 0,
        layers: 1,
    };
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    users.bind(fuzzing::VM_SLOT).unwrap();
    let mut s = Stream::new();
    s.first_barrier();
    let a = s.words.len();
    s.direct([200, 1, 1], [64, 1, 1]).barrier().terminate();
    s.words[a + 4..a + 8].copy_from_slice(&pack(
        "CDM Launch Word 1",
        &[("Pipeline", words - fuzzing::UVA)],
    ));
    write(stream, &s.words);
    let mut r = Recorder::default();
    compute::run(&job, &mut users, &mut r, &mut Default::default()).unwrap();
    assert_eq!(r.dispatches.len(), 1);
    assert!(r.dispatches[0].stores);
}

/// The code of the kernel `name` of the image atomic corpus (GZ16b,
/// `vmlab-hv-agx/tests/corpus/imga.jsonl`): the binary, its main offset and
/// its preamble's offset.
pub(super) fn imga_program(name: &str) -> (Vec<u8>, u64, u64) {
    let path = format!(
        "{}/../vmlab-hv-agx/tests/corpus/imga.jsonl",
        env!("CARGO_MANIFEST_DIR")
    );
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let p: serde_json::Value = serde_json::from_str(line).unwrap();
        if p["name"] == name {
            assert_eq!(p["has_preamble"], true, "{name}");
            let code = p["code"].as_str().unwrap();
            let code = (0..code.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&code[i..i + 2], 16).unwrap())
                .collect();
            return (
                code,
                p["main_offset"].as_u64().unwrap(),
                p["preamble_offset"].as_u64().unwrap(),
            );
        }
    }
    panic!("no {name} in the corpus imga.jsonl");
}

/// GD14 at the device (GZ16b): Mesa's `atomic_add_2d_r32ui` reaches its
/// image through the texture table's address in its uniforms and writes it
/// by address, so its launch runs alone between two waits. Between a store
/// of the image through its PBE slot (Mesa's `store_2d_r32ui`) and the
/// atomic, the job waits, which writes the stored image back to guest
/// memory, and forgets every host copy, so that the atomic reads guest
/// memory with the store in it (through GD4's copies too); after the
/// atomic the job waits and forgets again, so the next store's copy is read
/// from guest memory with the atomic in it. The atomic's dispatch binds no
/// storage image, holds an `atomic` (GD14's check follows it) and has the
/// table's address in its uniforms.
#[test]
fn a_launch_with_an_image_atomic_runs_alone_and_the_copies_are_made_again_after_it() {
    use super::compute;
    use super::fuzzing::{self, Scene};
    use super::image::{WrittenImage, encode_pbe};
    use super::miptree::{Element, Shape, Tiling};
    use super::queue::{Job, pipe};
    use super::target::{encode_texture_word, encode_uniform_word, usc};
    use super::texture::{Dimension, Texture, encode_texture};
    use super::uat::{PAGE, UserVm};
    use vm_memory::{Bytes, GuestAddress};

    let scene = Scene::new();
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(fuzzing::user_phys(va)))
            .unwrap();
    };
    let stream = fuzzing::UVA + 2 * PAGE;
    let words = fuzzing::UVA + 3 * PAGE;
    let heap = fuzzing::UVA + 4 * PAGE;
    let image_va = fuzzing::UVA + 5 * PAGE;
    let shape = Shape {
        tiling: Tiling::Gpu,
        element: Element::pixel(4),
        width: 16,
        height: 16,
        layers: 1,
        mipmapped: false,
        mipmapped_z: false,
        min_levels: 0,
        stride_levels: 0,
        linear_stride: 0,
        linear_layer_stride: 0,
        page_aligned_layers: false,
        compressed: false,
        samples: 1,
    };
    let tex = encode_texture(&Texture {
        dimension: Dimension::D2,
        channels: 0x21,
        kind: 2,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        first_level: 0,
        last_level: 0,
        address: image_va,
        acceleration: None,
        sparse: false,
        shape,
    });
    let pbe = encode_pbe(&WrittenImage {
        dimension: Dimension::D2,
        channels: 0x21,
        kind: 2,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        level: 0,
        address: image_va,
        shape,
    });
    // Image 0's pair, then null descriptors, as the driver uploads them;
    // the uniform word's 64-bit table address after them.
    let mut table = [tex, pbe].concat();
    table.resize(8 * 24, 0);
    write(heap, &table);
    let uniforms = heap + 0x100;
    write(uniforms, &heap.to_le_bytes());

    // The store's word list at `words`, the atomic's at `words + 0x100`.
    let (store, main) = img_program("store_2d_r32ui");
    let store_code = words + 0x400;
    let mut list = vec![usc::SHADER, 0];
    list.extend_from_slice(&((store_code + main - fuzzing::UVA) as u32).to_le_bytes());
    list.extend_from_slice(&encode_texture_word(0, 2, heap));
    list.extend_from_slice(&[usc::REGISTERS, 0x01, 0, 0, usc::NO_PRESHADER, 0]);
    write(words, &list);
    write(store_code, &store);
    let (atomic, main, preamble) = imga_program("atomic_add_2d_r32ui");
    let atomic_code = words + 0x1000;
    let mut list = vec![usc::SHADER, 0];
    list.extend_from_slice(&((atomic_code + main - fuzzing::UVA) as u32).to_le_bytes());
    list.extend_from_slice(&encode_uniform_word(0, 4, uniforms));
    list.extend_from_slice(&encode_texture_word(0, 2, heap));
    list.extend_from_slice(&[usc::REGISTERS, 0x01, 0, 0]);
    list.extend_from_slice(&[usc::PRESHADER, 0, 0, 0]);
    list.extend_from_slice(&((atomic_code + preamble - fuzzing::UVA) as u32).to_le_bytes());
    write(words + 0x100, &list);
    write(atomic_code, &atomic);

    let mut s = Stream::new();
    s.first_barrier();
    let mut launches = Vec::new();
    for list in [words, words + 0x100, words] {
        launches.push((s.words.len(), list));
        s.direct([16, 8, 1], [8, 8, 1]).barrier();
    }
    s.terminate();
    for (at, list) in launches {
        s.words[at + 4..at + 8].copy_from_slice(&pack(
            "CDM Launch Word 1",
            &[("Pipeline", list - fuzzing::UVA)],
        ));
    }
    write(stream, &s.words);
    let job = Job {
        pipe: pipe::COMPUTE,
        command: 0,
        vm_slot: fuzzing::VM_SLOT,
        stream,
        usc_base: fuzzing::UVA,
        attachments: Vec::new(),
        fragment: None,
        sampler_heap: 0,
        sampler_count: 0,
        layers: 1,
    };
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    users.bind(fuzzing::VM_SLOT).unwrap();
    let mut r = Recorder::default();
    compute::run(&job, &mut users, &mut r, &mut Default::default()).unwrap();
    let kinds: Vec<&str> = r
        .events
        .iter()
        .map(|e| e.split(' ').next().unwrap())
        .collect();
    assert_eq!(
        kinds,
        [
            "dispatch", "wait", "forget", "dispatch", "wait", "forget", "dispatch", "wait"
        ],
        "{:?}",
        r.events
    );
    let [first, atomic, last] = &r.dispatches[..] else {
        panic!("{:?}", r.events)
    };
    assert!(!first.by_address && !last.by_address);
    assert_eq!(first.images.len(), 1);
    assert!(atomic.by_address && atomic.stores);
    assert!(atomic.images.is_empty(), "{:?}", atomic.images);
    assert_eq!(atomic.uniforms[..8], heap.to_le_bytes());
}

/// The code of Mesa's `libagx_fill_uint4` (the corpus
/// `vmlab-hv-agx/tests/corpus/libagx.jsonl.gz`, its `code`): no preamble,
/// its arguments in uniforms 0 to 13, four `store`s of a word each.
const FILL_UINT4: &str = "f2011004f20511041e01c24658c006007e11860980007e15880980007e198a0980007e1d8c0980004521000e00c8f200880008000800080008000800";

/// C2 of `hv/docs/plans/phase-asahi/gz31-report/GZ31b.md`:
/// Mesa's `vkCmdClearColorImage` of an
/// image that is not compressed is `libagx_fill_uint4`, a kernel that
/// stores the colour by address, and deqp-vk records it after a copy into
/// the image, a kernel that writes the image through its PBE slot, in one
/// job. The job holds that image as a host storage image and writes it
/// back at the next wait over guest memory: without a wait between them
/// the copy's bytes landed over the clear's, and every clear read back as
/// what was copied in. So before a launch that stores, the job waits and
/// forgets the images it holds, which writes them back first; and a
/// launch with a storage image after one that stores waits for it, as its
/// image is read from guest memory when it is recorded.
#[test]
fn a_launch_that_stores_follows_the_write_back_of_the_images_before_it() {
    use super::compute;
    use super::fuzzing::{self, Scene};
    use super::image::{WrittenImage, encode_pbe};
    use super::miptree::{Element, Shape, Tiling};
    use super::queue::{Job, pipe};
    use super::target::{encode_texture_word, encode_uniform_word, usc};
    use super::texture::{Dimension, Texture, encode_texture};
    use super::uat::{PAGE, UserVm};
    use vm_memory::{Bytes, GuestAddress};
    use vmlab_hv_agx::isa::Op;

    let scene = Scene::new();
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(fuzzing::user_phys(va)))
            .unwrap();
    };
    let stream = fuzzing::UVA + 2 * PAGE;
    let words = fuzzing::UVA + 3 * PAGE;
    let heap = fuzzing::UVA + 4 * PAGE;
    let image_va = fuzzing::UVA + 5 * PAGE;
    let shape = Shape {
        tiling: Tiling::Gpu,
        element: Element::pixel(4),
        width: 16,
        height: 16,
        layers: 1,
        mipmapped: false,
        mipmapped_z: false,
        min_levels: 0,
        stride_levels: 0,
        linear_stride: 0,
        linear_layer_stride: 0,
        page_aligned_layers: false,
        compressed: false,
        samples: 1,
    };
    let tex = encode_texture(&Texture {
        dimension: Dimension::D2,
        channels: 0x21,
        kind: 2,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        first_level: 0,
        last_level: 0,
        address: image_va,
        acceleration: None,
        sparse: false,
        shape,
    });
    let pbe = encode_pbe(&WrittenImage {
        dimension: Dimension::D2,
        channels: 0x21,
        kind: 2,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        level: 0,
        address: image_va,
        shape,
    });
    let mut table = [tex, pbe].concat();
    table.resize(8 * 24, 0);
    write(heap, &table);

    // The image store's word list at `words`, the fill's at `words + 0x100`
    // with its arguments: the image's address, a layer stride and a colour.
    let (store, main) = img_program("store_2d_r32ui");
    let store_code = words + 0x400;
    let mut list = vec![usc::SHADER, 0];
    list.extend_from_slice(&((store_code + main - fuzzing::UVA) as u32).to_le_bytes());
    list.extend_from_slice(&encode_texture_word(0, 2, heap));
    list.extend_from_slice(&[usc::REGISTERS, 0x01, 0, 0, usc::NO_PRESHADER, 0]);
    write(words, &list);
    write(store_code, &store);
    let fill: Vec<u8> = (0..FILL_UINT4.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&FILL_UINT4[i..i + 2], 16).unwrap())
        .collect();
    let program = vmlab_hv_agx::program::from_parts(&fill, None).unwrap();
    assert!(program.main.iter().any(|i| i.op == Op::Store));
    let fill_code = words + 0x1000;
    let args = heap + 0x200;
    let mut a = image_va.to_le_bytes().to_vec();
    for w in [64u32, 0x11, 0x22, 0x33, 0x44] {
        a.extend_from_slice(&w.to_le_bytes());
    }
    write(args, &a);
    let mut list = vec![usc::SHADER, 0];
    list.extend_from_slice(&((fill_code - fuzzing::UVA) as u32).to_le_bytes());
    list.extend_from_slice(&encode_uniform_word(0, 14, args));
    list.extend_from_slice(&[usc::REGISTERS, 0x01, 0, 0, usc::NO_PRESHADER, 0]);
    write(words + 0x100, &list);
    write(fill_code, &fill);

    // A copy into the image, its clear, and a copy into it again.
    let mut s = Stream::new();
    s.first_barrier();
    let mut launches = Vec::new();
    for list in [words, words + 0x100, words] {
        launches.push((s.words.len(), list));
        s.direct([16, 8, 1], [8, 8, 1]).barrier();
    }
    s.terminate();
    for (at, list) in launches {
        s.words[at + 4..at + 8].copy_from_slice(&pack(
            "CDM Launch Word 1",
            &[("Pipeline", list - fuzzing::UVA)],
        ));
    }
    write(stream, &s.words);
    let job = Job {
        pipe: pipe::COMPUTE,
        command: 0,
        vm_slot: fuzzing::VM_SLOT,
        stream,
        usc_base: fuzzing::UVA,
        attachments: Vec::new(),
        fragment: None,
        sampler_heap: 0,
        sampler_count: 0,
        layers: 1,
    };
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    users.bind(fuzzing::VM_SLOT).unwrap();
    let mut r = Recorder::default();
    compute::run(&job, &mut users, &mut r, &mut Default::default()).unwrap();
    let kinds: Vec<&str> = r
        .events
        .iter()
        .map(|e| e.split(' ').next().unwrap())
        .collect();
    assert_eq!(
        kinds,
        [
            "dispatch", "wait", "forget", "dispatch", "wait", "dispatch", "wait"
        ],
        "{:?}",
        r.events
    );
    let [first, clear, last] = &r.dispatches[..] else {
        panic!("{:?}", r.events)
    };
    assert_eq!((first.images.len(), last.images.len()), (1, 1));
    assert!(!first.stores && !last.stores);
    assert!(clear.stores && !clear.by_address && clear.images.is_empty());
    assert_eq!(clear.uniforms[..8], image_va.to_le_bytes());

    // Two launches that store, with no image between them, still run
    // with no wait between them.
    let mut s = Stream::new();
    s.first_barrier();
    let mut launches = Vec::new();
    for _ in 0..2 {
        launches.push(s.words.len());
        s.direct([16, 8, 1], [8, 8, 1]).barrier();
    }
    s.terminate();
    for at in launches {
        s.words[at + 4..at + 8].copy_from_slice(&pack(
            "CDM Launch Word 1",
            &[("Pipeline", words + 0x100 - fuzzing::UVA)],
        ));
    }
    write(stream, &s.words);
    let mut r = Recorder::default();
    compute::run(&job, &mut users, &mut r, &mut Default::default()).unwrap();
    assert_eq!(r.events.len(), 3, "{:?}", r.events);
    assert!(r.events[0].starts_with("dispatch") && r.events[1].starts_with("dispatch"));
}

/// M1, M2 of `hv/docs/plans/phase-asahi/gz31-report/GZ31o.md`:
/// Mesa copies into an image through
/// a view in a format of its own, and deqp-vk's `format_reinterpret` then
/// loads it through a view in another, in one job. The job holds a host
/// storage image for each view, read from guest memory when it is made: a
/// second view in a format with other channels was refused ("two
/// descriptors in one job"), and one with other values of the same
/// channels (a kind) took the first view's image and its format, a wrong
/// result with no line. So a launch with another view of an image the job
/// holds waits for the launches before it and forgets the images, which
/// writes the first view back to guest memory before the second is read
/// from it. The same view again, and a view of another level, need
/// neither.
#[test]
fn a_launch_with_another_view_of_a_held_image_follows_its_write_back() {
    use super::compute;
    use super::fuzzing::{self, Scene};
    use super::image::{WrittenImage, encode_pbe};
    use super::miptree::{Element, Shape, Tiling};
    use super::queue::{Job, pipe};
    use super::target::{encode_texture_word, usc};
    use super::texture::{Dimension, Texture, encode_texture};
    use super::uat::{PAGE, UserVm};
    use vm_memory::{Bytes, GuestAddress};

    let scene = Scene::new();
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(fuzzing::user_phys(va)))
            .unwrap();
    };
    let stream = fuzzing::UVA + 2 * PAGE;
    let words = fuzzing::UVA + 3 * PAGE;
    let heap = fuzzing::UVA + 4 * PAGE;
    let image_va = fuzzing::UVA + 6 * PAGE;
    let shape = Shape {
        tiling: Tiling::Gpu,
        element: Element::pixel(4),
        width: 16,
        height: 16,
        layers: 1,
        mipmapped: true,
        mipmapped_z: false,
        min_levels: 0,
        stride_levels: 0,
        linear_stride: 0,
        linear_layer_stride: 0,
        page_aligned_layers: false,
        compressed: false,
        samples: 1,
    };
    let view = WrittenImage {
        dimension: Dimension::D2,
        channels: 0x21,
        kind: 2,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        level: 0,
        address: image_va,
        shape,
    };
    // The views: the copy's (r32 uint), the same again, the load's in
    // another kind of the same channels (r32 sint), one in other channels
    // (rg16), and the copy's view of level 1.
    let views = [
        view,
        view,
        WrittenImage { kind: 3, ..view },
        WrittenImage {
            channels: 0x23,
            ..view
        },
        WrittenImage { level: 1, ..view },
    ];
    assert!(!views[0].aliases(&views[1]));
    assert!(views[0].aliases(&views[2]) && views[2].aliases(&views[3]));
    assert!(!views[0].aliases(&views[4]) && !views[3].aliases(&views[4]));
    let (store, main) = img_program("store_2d_r32ui");
    let store_code = words + 0x400;
    write(store_code, &store);
    let mut s = Stream::new();
    s.first_barrier();
    let mut launches = Vec::new();
    for (i, v) in views.iter().enumerate() {
        // Each launch its own table of a texture and a PBE descriptor, and
        // its own word list.
        let table_at = heap + 0x100 * i as u64;
        let tex = encode_texture(&Texture {
            dimension: Dimension::D2,
            channels: v.channels,
            kind: v.kind,
            swizzle: [0, 1, 2, 3],
            srgb: false,
            first_level: v.level,
            last_level: v.level,
            address: image_va,
            acceleration: None,
            sparse: false,
            shape,
        });
        let mut table = [tex, encode_pbe(v)].concat();
        table.resize(0x100, 0);
        write(table_at, &table);
        let list_at = words + 0x40 * i as u64;
        let mut list = vec![usc::SHADER, 0];
        list.extend_from_slice(&((store_code + main - fuzzing::UVA) as u32).to_le_bytes());
        list.extend_from_slice(&encode_texture_word(0, 2, table_at));
        list.extend_from_slice(&[usc::REGISTERS, 0x01, 0, 0, usc::NO_PRESHADER, 0]);
        write(list_at, &list);
        launches.push((s.words.len(), list_at));
        s.direct([16, 8, 1], [8, 8, 1]).barrier();
    }
    s.terminate();
    for (at, list) in launches {
        s.words[at + 4..at + 8].copy_from_slice(&pack(
            "CDM Launch Word 1",
            &[("Pipeline", list - fuzzing::UVA)],
        ));
    }
    write(stream, &s.words);
    let job = Job {
        pipe: pipe::COMPUTE,
        command: 0,
        vm_slot: fuzzing::VM_SLOT,
        stream,
        usc_base: fuzzing::UVA,
        attachments: Vec::new(),
        fragment: None,
        sampler_heap: 0,
        sampler_count: 0,
        layers: 1,
    };
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    users.bind(fuzzing::VM_SLOT).unwrap();
    let mut r = Recorder::default();
    compute::run(&job, &mut users, &mut r, &mut Default::default()).unwrap();
    let kinds: Vec<&str> = r
        .events
        .iter()
        .map(|e| e.split(' ').next().unwrap())
        .collect();
    assert_eq!(
        kinds,
        [
            "dispatch", "dispatch", "wait", "forget", "dispatch", "wait", "forget", "dispatch",
            "dispatch", "wait"
        ],
        "{:?}",
        r.events
    );
    let seen: Vec<WrittenImage> = r.dispatches.iter().map(|d| d.images[0].image).collect();
    assert_eq!(seen, views);
}

/// GZ33f (C6 of GZ33d): dEQP's `image_sparse_memory_aliasing` binds one
/// memory to two sparse images, copies into the first and stores into the
/// second in one job, then reads the first back. Each is a host storage
/// image of the job, found by its address, so the two views at two
/// addresses were never other views of one image, and the wait wrote both
/// back in no order of the launches: the first's copy, written back after
/// the second's stores, replaced them, a wrong result with no line. So a
/// launch with a view at another address whose bytes are on a guest page
/// of a held image waits and forgets the images first, as GZ31o's other
/// views of one image do. A view at a third address on pages of its own
/// needs neither.
#[test]
fn a_launch_with_an_image_on_the_pages_of_a_held_image_follows_its_write_back() {
    use super::compute;
    use super::fuzzing::{self, Scene};
    use super::image::{WrittenImage, encode_pbe};
    use super::miptree::{Element, Shape, Tiling};
    use super::queue::{Job, pipe};
    use super::target::{encode_texture_word, usc};
    use super::texture::{Dimension, Texture, encode_texture};
    use super::uat::{PAGE, UserVm};
    use vm_memory::{Bytes, GuestAddress};

    let scene = Scene::new();
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(fuzzing::user_phys(va)))
            .unwrap();
    };
    let stream = fuzzing::UVA + 2 * PAGE;
    let words = fuzzing::UVA + 3 * PAGE;
    let heap = fuzzing::UVA + 4 * PAGE;
    let first_va = fuzzing::UVA + 6 * PAGE;
    let other_va = fuzzing::UVA + 7 * PAGE;
    // The VA after the scene's pages, bound to the first image's page, as
    // a sparse bind maps one memory at two images.
    let alias_va = fuzzing::UVA + fuzzing::USER_PAGES * PAGE;
    scene
        .memory
        .write_obj(
            fuzzing::user_phys(first_va) | 3 | (1 << 10),
            GuestAddress(fuzzing::USER_L0 + fuzzing::USER_PAGES * 8),
        )
        .unwrap();
    let shape = Shape {
        tiling: Tiling::Gpu,
        element: Element::pixel(4),
        width: 16,
        height: 16,
        layers: 1,
        mipmapped: false,
        mipmapped_z: false,
        min_levels: 0,
        stride_levels: 0,
        linear_stride: 0,
        linear_layer_stride: 0,
        page_aligned_layers: false,
        compressed: false,
        samples: 1,
    };
    let view = |address: u64| WrittenImage {
        dimension: Dimension::D2,
        channels: 0x21,
        kind: 2,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        level: 0,
        address,
        shape,
    };
    let views = [view(first_va), view(alias_va), view(other_va)];
    // Not other views of one image by their addresses: by their pages.
    assert!(!views[0].aliases(&views[1]) && !views[1].aliases(&views[2]));
    let (store, main) = img_program("store_2d_r32ui");
    let store_code = words + 0x400;
    write(store_code, &store);
    let mut s = Stream::new();
    s.first_barrier();
    let mut launches = Vec::new();
    for (i, v) in views.iter().enumerate() {
        let table_at = heap + 0x100 * i as u64;
        let tex = encode_texture(&Texture {
            dimension: Dimension::D2,
            channels: v.channels,
            kind: v.kind,
            swizzle: [0, 1, 2, 3],
            srgb: false,
            first_level: 0,
            last_level: 0,
            address: v.address,
            acceleration: None,
            sparse: false,
            shape,
        });
        let mut table = [tex, encode_pbe(v)].concat();
        table.resize(0x100, 0);
        write(table_at, &table);
        let list_at = words + 0x40 * i as u64;
        let mut list = vec![usc::SHADER, 0];
        list.extend_from_slice(&((store_code + main - fuzzing::UVA) as u32).to_le_bytes());
        list.extend_from_slice(&encode_texture_word(0, 2, table_at));
        list.extend_from_slice(&[usc::REGISTERS, 0x01, 0, 0, usc::NO_PRESHADER, 0]);
        write(list_at, &list);
        launches.push((s.words.len(), list_at));
        s.direct([16, 8, 1], [8, 8, 1]).barrier();
    }
    s.terminate();
    for (at, list) in launches {
        s.words[at + 4..at + 8].copy_from_slice(&pack(
            "CDM Launch Word 1",
            &[("Pipeline", list - fuzzing::UVA)],
        ));
    }
    write(stream, &s.words);
    let job = Job {
        pipe: pipe::COMPUTE,
        command: 0,
        vm_slot: fuzzing::VM_SLOT,
        stream,
        usc_base: fuzzing::UVA,
        attachments: Vec::new(),
        fragment: None,
        sampler_heap: 0,
        sampler_count: 0,
        layers: 1,
    };
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    users.bind(fuzzing::VM_SLOT).unwrap();
    let mut r = Recorder::default();
    compute::run(&job, &mut users, &mut r, &mut Default::default()).unwrap();
    let kinds: Vec<&str> = r
        .events
        .iter()
        .map(|e| e.split(' ').next().unwrap())
        .collect();
    assert_eq!(
        kinds,
        ["dispatch", "wait", "forget", "dispatch", "dispatch", "wait"],
        "{:?}",
        r.events
    );
    let seen: Vec<WrittenImage> = r.dispatches.iter().map(|d| d.images[0].image).collect();
    assert_eq!(seen, views);
}

/// The code of the kernel `name` of the Vulkan kernel corpus (#1843,
/// `vmlab-hv-agx/tests/corpus/vk_kernel.jsonl`): the bytes of its main
/// part and of its preamble, from Mesa's disassembly.
fn vk_kernel_program(name: &str) -> (Vec<u8>, Vec<u8>) {
    let path = format!(
        "{}/../vmlab-hv-agx/tests/corpus/vk_kernel.jsonl",
        env!("CARGO_MANIFEST_DIR")
    );
    let code = |disasm: &str| -> Vec<u8> {
        let mut out = Vec::new();
        for line in disasm.lines() {
            let hex = line.split_whitespace().nth(1).unwrap();
            for i in (0..hex.len()).step_by(2) {
                out.push(u8::from_str_radix(&hex[i..i + 2], 16).unwrap());
            }
        }
        out
    };
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let p: serde_json::Value = serde_json::from_str(line).unwrap();
        if p["name"] == name {
            return (
                code(p["main"].as_str().unwrap()),
                code(p["preamble"].as_str().unwrap()),
            );
        }
    }
    panic!("no {name} in the corpus vk_kernel.jsonl");
}

/// R2 of `GZ23-REPORT.md` (#1843): the Vulkan driver's read-back kernel
/// (`vkCmdCopyImageToBuffer`), whose preamble copies the descriptor of the
/// image from its set into state slot 0 and whose main part fetches it, is
/// a launch with one texture: the descriptor read from the set at the
/// address its uniforms name, an unsigned view of a 2D array at the image's
/// address, no sampler and no heap. A launch that samples follows a wait
/// for the launches before it, so guest memory holds what they stored.
#[test]
fn the_drivers_read_back_kernel_is_a_launch_that_samples_its_image() {
    use super::compute;
    use super::fuzzing::{self, Scene};
    use super::miptree::{Element, Shape, Tiling};
    use super::queue::{Job, pipe};
    use super::target::{encode_uniform_word, usc};
    use super::texture::{Dimension, Texture, encode_texture};
    use super::uat::{PAGE, UserVm};
    use vm_memory::{Bytes, GuestAddress};
    use vmlab_hv_agx::translate::TEXTURE_BINDING;

    let scene = Scene::new();
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(fuzzing::user_phys(va)))
            .unwrap();
    };
    let stream = fuzzing::UVA + 2 * PAGE;
    let words = fuzzing::UVA + 3 * PAGE;
    let code = words + 0x100;
    let set = fuzzing::UVA + 4 * PAGE;
    let root = set + 0x1000;
    let uniforms = set + 0x2000;
    let image_va = fuzzing::UVA + 5 * PAGE;
    let job = Job {
        pipe: pipe::COMPUTE,
        command: 0,
        vm_slot: fuzzing::VM_SLOT,
        stream,
        usc_base: fuzzing::UVA,
        attachments: Vec::new(),
        fragment: None,
        sampler_heap: 0,
        sampler_count: 0,
        layers: 1,
    };
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    users.bind(fuzzing::VM_SLOT).unwrap();

    // The image: rgba8 of 16 by 16, two layers, its unsigned view.
    let tex = encode_texture(&Texture {
        dimension: Dimension::D2Array,
        channels: 0x28,
        kind: 2,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        first_level: 0,
        last_level: 0,
        address: image_va,
        acceleration: None,
        sparse: false,
        shape: Shape {
            tiling: Tiling::Gpu,
            element: Element::pixel(4),
            width: 16,
            height: 16,
            layers: 2,
            mipmapped: false,
            mipmapped_z: false,
            min_levels: 0,
            stride_levels: 0,
            linear_stride: 0,
            linear_layer_stride: 0,
            page_aligned_layers: false,
            compressed: false,
            samples: 1,
        },
    });
    // The driver's push descriptor at 48 in its set; the root table and
    // the set in u0 to u3.
    write(set + 48, &tex);
    write(uniforms, &[root.to_le_bytes(), set.to_le_bytes()].concat());

    let (main, preamble) = vk_kernel_program("copy_rgba8");
    let preamble_code = code + 0x400;
    let mut list = vec![usc::SHADER, 0];
    list.extend_from_slice(&((code - fuzzing::UVA) as u32).to_le_bytes());
    list.extend_from_slice(&encode_uniform_word(0, 8, uniforms));
    list.extend_from_slice(&[usc::REGISTERS, 0x01, 0, 0]);
    list.extend_from_slice(&[usc::PRESHADER, 0, 0, 0]);
    list.extend_from_slice(&((preamble_code - fuzzing::UVA) as u32).to_le_bytes());
    write(words, &list);
    write(code, &main);
    write(preamble_code, &preamble);

    // Two copies, as the driver records two regions.
    let mut s = Stream::new();
    s.first_barrier();
    let a = s.words.len();
    s.direct([64, 32, 1], [32, 32, 1]).barrier();
    let b = s.words.len();
    s.direct([32, 32, 2], [32, 32, 1]).barrier().terminate();
    for at in [a, b] {
        s.words[at + 4..at + 8].copy_from_slice(&pack(
            "CDM Launch Word 1",
            &[("Pipeline", words - fuzzing::UVA)],
        ));
    }
    write(stream, &s.words);

    let mut r = Recorder::default();
    compute::run(&job, &mut users, &mut r, &mut Default::default()).unwrap();
    assert_eq!(
        r.events,
        [
            format!("dispatch {:#x} [2, 1, 1] of [32, 32, 1]", stream + a as u64),
            "wait".to_string(),
            format!("dispatch {:#x} [1, 1, 2] of [32, 32, 1]", stream + b as u64),
            "wait".to_string(),
        ]
    );
    for d in &r.dispatches {
        assert!(d.samples());
        assert!(d.stores && !d.by_address && d.images.is_empty());
        let t = &d.sampled.textures;
        assert_eq!(t.len(), 1, "{t:?}");
        assert_eq!(t[0].binding, TEXTURE_BINDING);
        assert_eq!(t[0].texture.address, image_va);
        assert_eq!(t[0].texture.dimension, Dimension::D2Array);
        assert_eq!(t[0].image.layers, 2);
        assert_eq!(t[0].image.format.format, ash::vk::Format::R8G8B8A8_UINT);
        assert!(d.sampled.samplers.is_empty() && d.sampled.heap.is_empty());
    }

    // A descriptor that does not decode is refused by name, with the
    // kernel.
    write(set + 48, &[0xffu8; 24]);
    let err = compute::run(
        &job,
        &mut users,
        &mut Recorder::default(),
        &mut Default::default(),
    )
    .unwrap_err();
    assert!(
        err.contains("the kernel of the launch at") && err.contains("texture 0"),
        "{err}"
    );
}

/// G6 of GZ27e (#1890): a kernel of Mesa's Vulkan driver that loads a
/// storage image and stores into another (`kload_image` of
/// `vmlab-hv-agx/tests/corpus/vk_kernel.jsonl`) binds no texture word. Its
/// preamble copies the texture descriptor of the loaded image into state
/// slot 0 and the PBE descriptor of the stored one into slot 1, from the
/// set at the address its uniforms name, and the main part's `smpi ... rw`
/// and `imgw` name those slots. Both descriptors are read where the state
/// stores read them: the loaded image is bound at slot 0, not written, and
/// the stored one at slot 1. The load's level is a uniform half the word
/// list fills, checked to be 0 when the launch runs. The sparse form of
/// the load (`ksparse_load`, dEQP's `sparseImageLoadARB`) finds its
/// descriptor the same way, and of a sparse image it is a fetch of a
/// sampled texture in sparse mode with its residency block (GZ27b). A
/// slot that neither a word nor a state store names is still refused by
/// name.
#[test]
fn a_kernel_loads_and_stores_the_storage_images_its_state_stores_name() {
    use super::compute;
    use super::fuzzing::{self, Scene};
    use super::image::{WrittenImage, encode_pbe};
    use super::miptree::{Element, Shape, Tiling};
    use super::queue::{Job, pipe};
    use super::target::{encode_uniform_word, usc};
    use super::texture::{Dimension, Texture, encode_texture};
    use super::uat::{PAGE, UserVm};
    use vm_memory::{Bytes, GuestAddress};

    let scene = Scene::new();
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(fuzzing::user_phys(va)))
            .unwrap();
    };
    let stream = fuzzing::UVA + 2 * PAGE;
    let words = fuzzing::UVA + 3 * PAGE;
    let code = words + 0x100;
    let set = fuzzing::UVA + 4 * PAGE;
    let src = fuzzing::UVA + 5 * PAGE;
    let dst = fuzzing::UVA + 6 * PAGE;
    let root = fuzzing::UVA + 7 * PAGE;
    let uniforms = root + 0x100;
    let job = Job {
        pipe: pipe::COMPUTE,
        command: 0,
        vm_slot: fuzzing::VM_SLOT,
        stream,
        usc_base: fuzzing::UVA,
        attachments: Vec::new(),
        fragment: None,
        sampler_heap: 0,
        sampler_count: 0,
        layers: 1,
    };
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    users.bind(fuzzing::VM_SLOT).unwrap();

    // Two r32ui images of 16 by 16: the loaded one's texture descriptor at
    // 8512 of the set, the stored one's PBE descriptor at 8584, where the
    // preamble's state stores read them.
    let shape = Shape {
        tiling: Tiling::Gpu,
        element: Element::pixel(4),
        width: 16,
        height: 16,
        layers: 1,
        mipmapped: false,
        mipmapped_z: false,
        min_levels: 0,
        stride_levels: 0,
        linear_stride: 0,
        linear_layer_stride: 0,
        page_aligned_layers: false,
        compressed: false,
        samples: 1,
    };
    let texture = |sparse| Texture {
        dimension: Dimension::D2,
        channels: 0x21,
        kind: 2,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        first_level: 0,
        last_level: 0,
        address: src,
        acceleration: None,
        sparse,
        shape,
    };
    let pbe = encode_pbe(&WrittenImage {
        dimension: Dimension::D2,
        channels: 0x21,
        kind: 2,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        level: 0,
        address: dst,
        shape,
    });
    write(set + 8512, &encode_texture(&texture(false)));
    write(set + 8584, &pbe);
    // u0 and u1 the root table, u2 and u3 the set, u6 and u7 what the
    // driver pushes after the two the preamble writes.
    let mut pushed = [root.to_le_bytes(), set.to_le_bytes()].concat();
    pushed.extend_from_slice(&[0u8; 12]);
    pushed.extend_from_slice(&u32::MAX.to_le_bytes());
    write(uniforms, &pushed);
    write(root, &[0u8; 32]);

    let mut s = Stream::new();
    s.first_barrier();
    let a = s.words.len();
    s.direct([16, 16, 1], [8, 8, 1]).barrier().terminate();
    s.words[a + 4..a + 8].copy_from_slice(&pack(
        "CDM Launch Word 1",
        &[("Pipeline", words - fuzzing::UVA)],
    ));
    write(stream, &s.words);
    let kernel = |name: &str| {
        let (main, preamble) = vk_kernel_program(name);
        let preamble_code = code + 0x400;
        let mut list = vec![usc::SHADER, 0];
        list.extend_from_slice(&((code - fuzzing::UVA) as u32).to_le_bytes());
        list.extend_from_slice(&encode_uniform_word(0, 16, uniforms));
        list.extend_from_slice(&[usc::REGISTERS, 0x01, 0, 0]);
        list.extend_from_slice(&[usc::PRESHADER, 0, 0, 0]);
        list.extend_from_slice(&((preamble_code - fuzzing::UVA) as u32).to_le_bytes());
        write(words, &list);
        write(code, &main);
        write(preamble_code, &preamble);
    };

    kernel("kload_image");
    let mut r = Recorder::default();
    compute::run(&job, &mut users, &mut r, &mut Default::default()).unwrap();
    let d = &r.dispatches[0];
    let mut got: Vec<(u32, bool, u64)> = d
        .images
        .iter()
        .map(|u| (u.slot, u.written, u.image.address))
        .collect();
    got.sort();
    assert_eq!(got, [(0, false, src), (1, true, dst)]);
    assert!(!d.by_address);

    // The load's level is u6l, which the word list fills with 0 and no
    // instruction writes: another value there is refused by name.
    write(uniforms + 24, &1u32.to_le_bytes());
    let err = compute::run(
        &job,
        &mut users,
        &mut Recorder::default(),
        &mut Default::default(),
    )
    .unwrap_err();
    assert!(err.contains("at level 1, from u6l, not 0"), "{err}");
    write(uniforms + 24, &0u32.to_le_bytes());

    // The sparse load reads the same slot. A sparse image there, whose
    // page table at its address enables no page, is a fetch of a sampled
    // texture in sparse mode, not a storage image: the stored image alone
    // is bound as one, and the texture's residency block follows the
    // uniforms.
    kernel("ksparse_load");
    write(set + 8512, &encode_texture(&texture(true)));
    write(src, &[0u8; 2048]);
    let mut r = Recorder::default();
    compute::run(&job, &mut users, &mut r, &mut Default::default()).unwrap();
    let d = &r.dispatches[0];
    let got: Vec<(u32, bool, u64)> = d
        .images
        .iter()
        .map(|u| (u.slot, u.written, u.image.address))
        .collect();
    assert_eq!(got, [(1, true, dst)]);
    let t = &d.sampled.textures;
    assert_eq!(t.len(), 1, "{t:?}");
    assert!(t[0].texture.sparse && t[0].texture.address == src);
    assert!(d.uniforms.len() > 32, "{}", d.uniforms.len());

    // With no state store and no word, the slots are named by nobody:
    // the main part alone, its preamble a `stop`.
    write(code + 0x400, &[0x88, 0x00]);
    let err = compute::run(
        &job,
        &mut users,
        &mut Recorder::default(),
        &mut Default::default(),
    )
    .unwrap_err();
    assert!(
        err.contains("no texture word and no state store names state slot"),
        "{err}"
    );
}

/// GZ19: a kernel's code is read past the first 0x1000 bytes and past the
/// end of its page, a page more each time its `stop` is not found yet, as
/// the tessellator kernels of libagx are longer than 0x1000 bytes. Code
/// that has no `stop` within [`MAX_CODE`](super::background::MAX_CODE)
/// fails by name.
#[test]
fn a_kernel_longer_than_a_page_is_read_to_its_stop_across_pages() {
    use super::background;
    use super::fuzzing::{self, Scene};
    use super::target::usc;
    use super::uat::{PAGE, UserVm};
    use vm_memory::{Bytes, GuestAddress};
    use vmlab_hv_agx::isa::Op;

    let scene = Scene::new();
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(fuzzing::user_phys(va)))
            .unwrap();
    };
    let words = fuzzing::UVA + 3 * PAGE;
    let code = fuzzing::UVA + 4 * PAGE + 0x100;
    let mut list = vec![usc::SHADER, 0];
    list.extend_from_slice(&((code - fuzzing::UVA) as u32).to_le_bytes());
    list.extend_from_slice(&[usc::REGISTERS, 0x01, 0, 0, usc::NO_PRESHADER, 0]);
    write(words, &list);
    // 3,000 moves of 6 bytes, 0x4650 bytes: to the next page, then `stop`.
    let moves = 3000;
    let mut program = Vec::new();
    for _ in 0..moves {
        program.extend_from_slice(&[0x7e, 0x01, 0x84, 0x09, 0x80, 0x00]);
    }
    program.extend_from_slice(&[0x88, 0x00]);
    write(code, &program);
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    users.bind(fuzzing::VM_SLOT).unwrap();
    let words_list = background::usc(&mut users, fuzzing::VM_SLOT, words, "the kernel").unwrap();
    let read = background::program(
        &mut users,
        fuzzing::VM_SLOT,
        fuzzing::UVA,
        &words_list,
        "the kernel",
    )
    .unwrap();
    assert_eq!(read.main.len(), moves + 1);
    assert_eq!(read.main.last().unwrap().op, Op::Stop);
    assert!(read.main[..moves].iter().all(|i| i.op == Op::Mov));

    // The same moves with no `stop`, to the end of the mapping: refused.
    let mut endless = Vec::new();
    while endless.len() + 6 <= (3 * PAGE - 0x100) as usize {
        endless.extend_from_slice(&[0x7e, 0x01, 0x84, 0x09, 0x80, 0x00]);
    }
    write(code, &endless);
    let e = background::program(
        &mut users,
        fuzzing::VM_SLOT,
        fuzzing::UVA,
        &words_list,
        "the kernel",
    )
    .unwrap_err();
    assert!(e.starts_with("the kernel: the main at"), "{e}");
}

/// #1916: the render's count with its carry cannot wrap under its limit.
/// A render of 16384x16384 with 64 layers runs 2^34 invocations; when each
/// adds one chunk, the 32-bit count alone wraps four times and ends at 0,
/// under every limit. With the carry the count is 2^34 chunks, past the
/// highest limit `render_chunk_limit` gives.
#[test]
fn a_render_count_with_its_carry_is_past_its_limit_after_a_wrap() {
    let invocations: u64 = 16384 * 16384 * 64;
    let (count, carry) = (invocations as u32, (invocations >> 32) as u32);
    assert_eq!((count, carry), (0, 4));
    let highest = u64::from(cdm::render_chunk_limit(u64::MAX));
    assert!(u64::from(count) <= highest, "the low half alone misses it");
    assert_eq!(cdm::render_count(count, carry), invocations);
    assert!(cdm::render_count(count, carry) > highest);
    assert!(cdm::render_count(0, 1) > highest);
    assert_eq!(cdm::render_count(u32::MAX, 0), highest);
    assert_eq!(cdm::render_count(7, 0), 7);
}

/// GZ28v: a kernel whose preamble copies a texture and its sampler from an
/// offset it computes (class B of GZ21, `opaque_type_indexing.sampler
/// .uniform.compute`: `load ts0, du4, r4` and `load ss1, du4, r4` after
/// `iadd r4, r4, 24`) runs its probe first, after the launches before it,
/// and then its real form with the table of what the probe found: the
/// texture descriptor at the texture's key, decoded, and the host sampler
/// of the sampler descriptor at the sampler's key. A probe that found
/// nothing gives a table of one blank image and one default sampler.
#[test]
fn a_kernel_with_a_descriptor_at_a_computed_offset_runs_its_probe_first() {
    use super::compute::{self, KernelComputed};
    use super::fuzzing::{self, Scene};
    use super::miptree::{Element, Shape, Tiling};
    use super::queue::{Job, pipe};
    use super::target::{encode_uniform_word, usc};
    use super::texture::{Dimension, Texture, encode_texture};
    use super::uat::{PAGE, UserVm};
    use vm_memory::{Bytes, GuestAddress};
    use vmlab_hv_agx::translate::SAMPLER_KEY;

    let scene = Scene::new();
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(fuzzing::user_phys(va)))
            .unwrap();
    };
    let stream = fuzzing::UVA + 2 * PAGE;
    let words = fuzzing::UVA + 3 * PAGE;
    let code = words + 0x100;
    let set = fuzzing::UVA + 4 * PAGE;
    let uniforms = set + 0x2000;
    let image_va = fuzzing::UVA + 5 * PAGE;
    let job = Job {
        pipe: pipe::COMPUTE,
        command: 0,
        vm_slot: fuzzing::VM_SLOT,
        stream,
        usc_base: fuzzing::UVA,
        attachments: Vec::new(),
        fragment: None,
        sampler_heap: 0,
        sampler_count: 0,
        layers: 1,
    };
    let mut users = UserVm::new(scene.memory.clone(), fuzzing::TTBS);
    users.bind(fuzzing::VM_SLOT).unwrap();

    let tex = encode_texture(&Texture {
        dimension: Dimension::D2,
        channels: 0x28,
        kind: 0,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        first_level: 0,
        last_level: 0,
        address: image_va,
        acceleration: None,
        sparse: false,
        shape: Shape {
            tiling: Tiling::Gpu,
            element: Element::pixel(4),
            width: 16,
            height: 16,
            layers: 1,
            mipmapped: false,
            mipmapped_z: false,
            min_levels: 0,
            stride_levels: 0,
            linear_stride: 0,
            linear_layer_stride: 0,
            page_aligned_layers: false,
            compressed: false,
            samples: 1,
        },
    });
    // Element 2 of an array of combined image samplers of 64 bytes: the
    // texture at 128 of the set and its sampler 24 bytes after it.
    let offset = 128u64;
    write(set + offset, &tex);
    write(set + offset + 24, &[0u8; 8]);
    // u4 and u5 the set, u10 the offset.
    let mut u = vec![0u8; 32];
    u[..8].copy_from_slice(&set.to_le_bytes());
    u[24..28].copy_from_slice(&(offset as u32).to_le_bytes());
    write(uniforms, &u);

    let hex = |parts: &[&str]| -> Vec<u8> {
        let s: String = parts.concat();
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    };
    // `mov r4, u10`, `load ts0, du4, r4`, `iadd r4, ^r4.sx, 24`,
    // `load ss1, du4, r4`, `stop`; the main part
    // `smpf r0_r1_r2_r3, ts0, ss1, ^r0, 0, 2d, xyzw, auto_lod` and `stop`.
    let preamble = hex(&[
        "7e1194098000",
        "ed00102000000010",
        "0e11c88601000000",
        "ad01112000000010",
        "8800",
    ]);
    let main = hex(&["3101400000620f01", "8800"]);
    let preamble_code = code + 0x400;
    let mut list = vec![usc::SHADER, 0];
    list.extend_from_slice(&((code - fuzzing::UVA) as u32).to_le_bytes());
    list.extend_from_slice(&encode_uniform_word(8, 16, uniforms));
    list.extend_from_slice(&[usc::REGISTERS, 0x01, 0, 0]);
    list.extend_from_slice(&[usc::PRESHADER, 0, 0, 0]);
    list.extend_from_slice(&((preamble_code - fuzzing::UVA) as u32).to_le_bytes());
    write(words, &list);
    write(code, &main);
    write(preamble_code, &preamble);

    let mut s = Stream::new();
    s.first_barrier();
    let a = s.words.len();
    s.direct([32, 1, 1], [32, 1, 1]).barrier().terminate();
    s.words[a + 4..a + 8].copy_from_slice(&pack(
        "CDM Launch Word 1",
        &[("Pipeline", words - fuzzing::UVA)],
    ));
    write(stream, &s.words);

    let at = stream + a as u64;
    let texture_key = set + offset;
    let sampler_key = (set + offset + 24) | SAMPLER_KEY;
    let mut r = Recorder {
        probe_keys: vec![sampler_key, texture_key],
        ..Recorder::default()
    };
    compute::run(&job, &mut users, &mut r, &mut Default::default()).unwrap();
    assert_eq!(
        r.events,
        [
            format!("probe {at:#x}"),
            format!("dispatch {at:#x} [1, 1, 1] of [32, 1, 1]"),
            "wait".to_string(),
        ]
    );
    let probe = &r.dispatches[0];
    assert_eq!(probe.computed, KernelComputed::Probe);
    assert!(!probe.stores && !probe.samples());
    let real = &r.dispatches[1];
    assert!(real.samples());
    let KernelComputed::Table { keys, parts, .. } = &real.computed else {
        panic!("{:?}", real.computed);
    };
    // The texture first, then the sampler, as the table sorts them.
    assert_eq!(keys, &vec![texture_key, sampler_key]);
    assert_eq!(parts.textures.len(), 1);
    assert_eq!(parts.textures[0].texture.address, image_va);
    assert_eq!(
        parts.textures[0].binding,
        vmlab_hv_agx::translate::TABLE_BINDING
    );
    assert!(parts.blank.is_none());
    assert_eq!(parts.samplers.len(), 1);

    // A probe that found nothing: one blank image, one default sampler.
    let mut r = Recorder::default();
    compute::run(&job, &mut users, &mut r, &mut Default::default()).unwrap();
    let KernelComputed::Table { keys, parts, .. } = &r.dispatches[1].computed else {
        panic!("{:?}", r.dispatches[1].computed);
    };
    assert_eq!(keys, &vec![vmlab_hv_agx::translate::EMPTY_KEY]);
    assert!(parts.textures.is_empty() && parts.blank.is_some());
    assert_eq!(parts.samplers.len(), 1);
}

/// GZ32a (GU25): the budget of a render pinned for a measurement is a
/// decimal count of steps, held to one step and to the render's most, and
/// anything else pins nothing.
#[test]
fn a_pinned_render_budget_is_a_count_of_steps_within_the_renders_most() {
    assert_eq!(cdm::pinned_render_steps(None), None);
    assert_eq!(cdm::pinned_render_steps(Some("")), None);
    assert_eq!(cdm::pinned_render_steps(Some("a tenth")), None);
    assert_eq!(cdm::pinned_render_steps(Some("-1")), None);
    assert_eq!(
        cdm::pinned_render_steps(Some("429496729")),
        Some(429_496_729)
    );
    assert_eq!(
        cdm::pinned_render_steps(Some(" 429496729\n")),
        Some(429_496_729)
    );
    assert_eq!(cdm::pinned_render_steps(Some("0")), Some(1));
    let past = Some("8589934592");
    assert_eq!(cdm::pinned_render_steps(past), Some(cdm::MAX_RENDER_STEPS));
}

/// The parts of a render of `extent` under `budget`, each next part sized
/// from a thread's most of `most_chunks` chunks (GZ32l), until they reach
/// the end of the render area or `limit` parts: their regions, in order.
fn render_parts_of(
    extent: (u32, u32),
    budget: u64,
    most_chunks: u32,
    limit: usize,
) -> Vec<cdm::Region> {
    render_parts_at(extent, budget, most_chunks, limit, 0)
}

/// [`render_parts_of`] at the start in parts `run` of the render (GD33 of
/// GS1): its first part and each next one sized at that start's divisor.
fn render_parts_at(
    extent: (u32, u32),
    budget: u64,
    most_chunks: u32,
    limit: usize,
    run: u32,
) -> Vec<cdm::Region> {
    let all = u64::from(extent.0) * u64::from(extent.1);
    let most = cdm::thread_most_steps(most_chunks);
    let mut out = Vec::new();
    let (mut area, mut pixels) = (
        cdm::Area::new(extent),
        cdm::first_render_part_of(budget, most, run),
    );
    while out.len() < limit
        && let Some(region) = area.take(pixels)
    {
        assert!(
            (1..=pixels).contains(&region.pixels()),
            "{extent:?}: {region:?} of at most {pixels}"
        );
        pixels = cdm::next_render_part_after(all, region.pixels(), budget, most_chunks, run);
        out.push(region);
    }
    out
}

/// GD29 and GD30 of GZ32l (design row GZ31t): the parts of a render cover
/// each pixel of its render area once, at every size of the area, every
/// budget of a render and every most of a thread's steps: whole rows where
/// eight rows fit, else a block.
#[test]
fn the_parts_of_a_render_cover_each_pixel_once_at_every_size_and_budget() {
    let extents = [
        (1, 1),
        (1, 9),
        (9, 1),
        (7, 5),
        (100, 70),
        (256, 256),
        (1000, 3),
    ];
    let budgets = [
        1,
        300,
        100_000,
        cdm::MAX_THREAD_STEPS,
        cdm::MAX_RENDER_STEPS / 10,
        cdm::MAX_RENDER_STEPS,
    ];
    for extent in extents {
        for budget in budgets {
            for (most, run) in [0, 3, 1790, 1 << 15]
                .into_iter()
                .flat_map(|m| (0..cdm::MAX_RENDER_STARTS).map(move |r| (m, r)))
            {
                let regions = render_parts_at(extent, budget, most, usize::MAX, run);
                let mut seen = vec![0u8; (extent.0 * extent.1) as usize];
                for r in &regions {
                    for y in r.y..r.y + r.height {
                        for x in r.x..r.x + r.width {
                            seen[(y * extent.0 + x) as usize] += 1;
                        }
                    }
                }
                let what = format!("{extent:?}, budget {budget}, most {most}, start {run}");
                assert!(seen.iter().all(|&n| n == 1), "{what}: {seen:?}");
            }
        }
    }
    // A large area under a large budget too: the parts are cut from what is
    // left, so they cover the area once when their pixels add up to it.
    for extent in [(1920, 1080), (16384, 16384)] {
        let regions = render_parts_of(extent, cdm::MAX_RENDER_STEPS, 3, usize::MAX);
        let pixels: u64 = regions.iter().map(|r| r.pixels()).sum();
        assert_eq!(
            pixels,
            u64::from(extent.0) * u64::from(extent.1),
            "{extent:?}"
        );
        assert!(regions.len() < cdm::MAX_RENDER_PARTS as usize, "{extent:?}");
    }
}

/// G2120 (card #3522): a render of 3840 by 2160 pixels whose first rows cost
/// nothing, and then 256 rows of 256 pixels that cost 81,152 steps each. A part
/// that counted nothing does not let the next one grow past
/// [`cdm::unmeasured_render_part`], so no part is past the budget of the
/// render. Such a render stores, so it could not start again.
#[test]
fn a_render_part_after_parts_that_counted_nothing_stays_under_the_budget() {
    let (extent, budget) = ((3840u32, 2160u32), cdm::MAX_RENDER_STEPS);
    let all = u64::from(extent.0) * u64::from(extent.1);
    let cost = |r: &cdm::Region| {
        let rows = (r.y..r.y + r.height)
            .filter(|y| (900..1156).contains(y))
            .count() as u64;
        let from = r.x.max(1000);
        let to = (r.x + r.width).min(1256);
        rows * u64::from(to.saturating_sub(from)) * 81_152
    };
    let (mut area, mut chunks, mut parts) = (cdm::Area::new(extent), 0u32, 0u32);
    let (mut pixels, mut heaviest) = (cdm::first_render_part_of(budget, 0, 0), 0);
    while let Some(region) = area.take(pixels) {
        let steps = cost(&region);
        heaviest = heaviest.max(steps);
        if steps != 0 {
            chunks = 81_152 >> vmlab_hv_agx::translate::RENDER_CHUNK_SHIFT;
        }
        parts += 1;
        pixels = cdm::next_render_part_after(all, region.pixels(), budget, chunks, 0);
    }
    assert!(heaviest > 0 && heaviest <= budget, "{heaviest} steps");
    assert!(parts < 400, "{parts} parts");
    // The whole band is past the budget, so one part could not hold it.
    assert!(256 * 256 * 81_152 > budget);
    // A render of the largest size that counts nothing stays in its parts.
    let regions = render_parts_of((16384, 16384), budget, 0, usize::MAX);
    assert!(
        regions.len() < cdm::MAX_RENDER_PARTS as usize / 2,
        "{}",
        regions.len()
    );
}

/// The submissions of a render of `extent` that costs `cost` steps in a region
/// and `most` in its longest thread, as the renderer and `next-part.comp` run
/// them (G2120): for each its parts that ran and the steps of each. A part
/// takes `ns` on the device.
fn submissions_of(
    extent: (u32, u32),
    most: u64,
    ns: u64,
    cost: impl Fn(&cdm::Region) -> u64,
) -> Vec<Vec<(cdm::Region, u64)>> {
    let budget = cdm::MAX_RENDER_STEPS;
    let chunk = 1u64 << vmlab_hv_agx::translate::RENDER_CHUNK_SHIFT;
    let all = u64::from(extent.0) * u64::from(extent.1);
    let mut out: Vec<Vec<(cdm::Region, u64)>> = Vec::new();
    let mut area = cdm::Area::new(extent);
    let mut parts = Vec::from_iter(area.take(cdm::first_render_part(budget)));
    let mut known = 0u32;
    loop {
        let (sized_for, held) = (known, cdm::submission_chunks(budget));
        let (mut ran, mut chunks) = (Vec::new(), 0);
        for region in &parts {
            let steps = cost(region);
            ran.push((*region, steps));
            chunks += steps / chunk;
            if steps != 0 {
                known = known.max((most / chunk) as u32);
            }
            // `next-part.comp`.
            if known > sized_for || chunks > u64::from(held) {
                break;
            }
        }
        let (n, last) = (ran.len(), ran[ran.len() - 1].0);
        out.push(ran);
        area.give_back(&parts[n..]);
        if area.is_empty() {
            return out;
        }
        let took = cdm::SubmissionTime {
            host_ns: u64::MAX,
            device_ns: Some(ns * n as u64),
        };
        parts = cdm::parts_together(&mut area, cdm::next_parts(n, took), last, |before| {
            cdm::next_render_part_after(all, before.pixels(), budget, known, 0)
        });
    }
}

/// G2120 (card #3561): the render of
/// [`a_render_part_after_parts_that_counted_nothing_stays_under_the_budget`] in
/// submissions of many parts. They cover each pixel once, no part is past the
/// budget of a render and no submission past one and a half, the last part is
/// alone, and about 300 parts take few submissions.
#[test]
fn many_parts_of_a_render_share_a_submission_under_its_budget() {
    let (extent, budget) = ((3840u32, 2160u32), cdm::MAX_RENDER_STEPS);
    let cost = |r: &cdm::Region| {
        let rows = (r.y..r.y + r.height).filter(|y| (900..1156).contains(y));
        let from = r.x.max(1000);
        let to = (r.x + r.width).min(1256);
        rows.count() as u64 * u64::from(to.saturating_sub(from)) * 81_152
    };
    let submissions = submissions_of(extent, 81_152, 300_000, cost);
    let parts: Vec<_> = submissions.iter().flatten().collect();
    let mut seen = vec![0u8; 3840 * 2160];
    for (r, steps) in &parts {
        for y in r.y..r.y + r.height {
            let at = (y * 3840 + r.x) as usize;
            seen[at..at + r.width as usize]
                .iter_mut()
                .for_each(|n| *n += 1);
        }
        assert!(*steps <= budget, "{r:?}: {steps} steps");
    }
    assert!(seen.iter().all(|&n| n == 1), "a pixel twice or not at all");
    for s in &submissions {
        let steps: u64 = s.iter().map(|(_, steps)| steps).sum();
        assert!(steps <= budget + budget / 2, "{steps} steps");
        assert!(s.len() <= cdm::MAX_PARTS_TOGETHER);
    }
    assert_eq!(submissions.last().map(Vec::len), Some(1));
    assert!(parts.len() > 250, "{} parts", parts.len());
    assert!(submissions.len() < 16, "{} submissions", submissions.len());
    // Slow parts stay alone: 50 ms of the device are a submission.
    let slow = submissions_of(extent, 81_152, 60_000_000, cost);
    assert!(slow.iter().all(|s| s.len() == 1));
}

/// GD30 of GZ32l: the first part is as many pixels as the budget holds at
/// a thread's most, 512 at the whole budget; each next part as many as the
/// budget holds at twice the most steps of one thread so far, at most
/// eight times the part before. The heaviest of the 37 cases (a thread of
/// 458,240 steps, Y5 of GZ31y) takes 512 pixels, then at most
/// 4,096, then at most 4,681, which are 16 rows: its render of 256 by 256
/// pixels runs in 17 parts, where the design estimated 33 at 2,000 pixels a
/// part.
#[test]
fn a_render_part_is_sized_from_the_most_steps_of_a_thread() {
    assert_eq!(cdm::first_render_part(cdm::MAX_RENDER_STEPS), 512);
    assert_eq!(cdm::first_render_part(1), 1);
    assert_eq!(cdm::thread_most_steps(0), 256);
    assert_eq!(cdm::thread_most_steps(3), 1024);
    // Card #3598: the thread reports at 16 chunks, and then at 32.
    assert_eq!(cdm::thread_most_steps(8), 16 << 8);
    assert_eq!(cdm::thread_most_steps(16), 32 << 8);
    let most = cdm::thread_most_steps(458_240 >> 8);
    assert_eq!(
        cdm::next_render_part(4096, cdm::MAX_RENDER_STEPS, most),
        cdm::MAX_RENDER_STEPS / (2 * most)
    );
    assert_eq!(cdm::MAX_RENDER_STEPS / (2 * most), 4681);
    assert_eq!(
        cdm::next_render_part(512, cdm::MAX_RENDER_STEPS, most),
        4096
    );
    // At most eight times the part before, and at least one pixel.
    assert_eq!(cdm::next_render_part(10, cdm::MAX_RENDER_STEPS, 256), 80);
    assert_eq!(cdm::next_render_part(10, 1, u64::MAX), 1);
    assert_eq!(cdm::next_render_part(0, 1 << 20, 256), 8);
    let parts = render_parts_of((256, 256), cdm::MAX_RENDER_STEPS, 458_240 >> 8, usize::MAX);
    assert_eq!(parts.len(), 17);
    assert_eq!(parts[0].pixels(), 512);
    assert!(parts[1].pixels() <= 4096);
    assert_eq!(parts[8].pixels(), 16 * 256);
    assert_eq!(cdm::MAX_RENDER_PARTS, 4096);
}

/// G2120 (card #3561): eight or more whole rows where a part holds them, else a
/// block about as wide as high with even edges, and what is given back is taken
/// again in the same order.
#[test]
fn a_part_of_a_render_is_whole_rows_or_a_block() {
    let region = |x, y, width, height| cdm::Region {
        x,
        y,
        width,
        height,
    };
    // The most pixels at twice 831,488 steps, the longest thread of c3561b3.
    let max = cdm::MAX_RENDER_STEPS / (2 * 831_488);
    let mut area = cdm::Area::new((3840, 2160));
    assert_eq!(area.take(3840 * 9), Some(region(0, 0, 3840, 8)));
    assert_eq!(area.take(max), Some(region(0, 8, 48, 48)));
    let two = [area.take(max).unwrap(), area.take(max).unwrap()];
    assert_eq!(two, [region(48, 8, 48, 48), region(96, 8, 48, 48)]);
    area.give_back(&two);
    assert_eq!(area.take(max), Some(two[0]));
    // Fewer pixels than the row of blocks is high: a block of that row.
    assert_eq!(area.take(100), Some(region(96, 8, 8, 12 & !7)));
    assert_eq!(area.take(5), Some(region(104, 8, 2, 2)));
    assert_eq!(area.take(1), Some(region(106, 8, 1, 1)));
}

/// GD29 of GZ32l: a draw's scissor cut to the region of a part: inside,
/// across each edge, and outside it, where it is empty.
#[test]
fn a_scissor_is_cut_to_the_region_of_a_part() {
    let region = cdm::Region {
        x: 10,
        y: 20,
        width: 30,
        height: 2,
    };
    assert_eq!(region.pixels(), 60);
    assert_eq!(region.clip((0, 0, 100, 70)), (10, 20, 30, 2));
    assert_eq!(region.clip((15, 21, 5, 1)), (15, 21, 5, 1));
    assert_eq!(region.clip((35, 0, 100, 21)), (35, 20, 5, 1));
    assert_eq!(region.clip((0, 0, 5, 5)).2 * region.clip((0, 0, 5, 5)).3, 0);
    assert_eq!(region.clip((50, 30, 5, 5)).2, 0);
    assert_eq!(region.clip((50, 30, 5, 5)).3, 0);
}

/// GD33 of GS1 (design row GZ32o): each start in parts of a render that
/// stores nothing sizes its parts at a divisor that doubles, twice the
/// most steps of one thread, then four, eight and sixteen times, the
/// first part of a start after the first divided the same way, and there
/// are at most four starts. The first start is GZ32l's, unchanged. At the
/// fourth start a part whose every pixel holds sixteen threads of the
/// most steps fits the budget: sixteen layers of overdraw (GR26).
#[test]
fn each_start_in_parts_after_a_refused_part_sizes_its_parts_smaller() {
    assert_eq!(cdm::MAX_RENDER_STARTS, 4);
    let divisors: Vec<u64> = (0..cdm::MAX_RENDER_STARTS)
        .map(cdm::render_divisor)
        .collect();
    assert_eq!(divisors, [2, 4, 8, 16]);
    let budget = cdm::MAX_RENDER_STEPS;
    let most = cdm::thread_most_steps(3);
    // The first start: GZ32l's first part and next parts.
    assert_eq!(cdm::first_render_part_of(budget, most, 0), 512);
    assert_eq!(cdm::first_render_part_of(budget, 0, 0), 512);
    for pixels in [1, 512, 4096, 1 << 20] {
        assert_eq!(
            cdm::next_render_part_of(pixels, budget, most, 0),
            cdm::next_render_part(pixels, budget, most)
        );
    }
    // Each start after: its first part and its parts held at its divisor.
    for start in 1..cdm::MAX_RENDER_STARTS {
        let held = budget / (most * cdm::render_divisor(start));
        assert_eq!(cdm::first_render_part_of(budget, most, start), held);
        assert_eq!(
            cdm::next_render_part_of(held, budget, most, start),
            held,
            "start {start}"
        );
        assert_eq!(
            cdm::next_render_part_of(10, budget, most, start),
            80,
            "start {start}: at most eight times the part before"
        );
        assert_eq!(
            cdm::first_render_part_of(budget, most, start - 1).max(cdm::next_render_part_of(
                1 << 30,
                budget,
                most,
                start - 1
            )),
            2 * held,
            "start {start}: half the parts of the start before"
        );
    }
    // The fourth start holds sixteen layers of the most steps a pixel.
    for budget in [1u64 << 14, 7_000_000, 3_500_000, cdm::MAX_RENDER_STEPS] {
        for chunks in [0u32, 3, 1790] {
            let most = cdm::thread_most_steps(chunks);
            let last = cdm::MAX_RENDER_STARTS - 1;
            let first = cdm::first_render_part_of(budget, most, last);
            let next = cdm::next_render_part_of(1 << 30, budget, most, last);
            for pixels in [first, next] {
                assert!(
                    pixels == 1 || pixels * 16 * most <= budget,
                    "budget {budget}, most {most}: {pixels} pixels"
                );
            }
        }
    }
    // At least one pixel, and the divisor past the last start stays.
    assert_eq!(cdm::first_render_part_of(1, u64::MAX, 3), 1);
    assert_eq!(
        cdm::render_divisor(9),
        cdm::render_divisor(cdm::MAX_RENDER_STARTS)
    );
}

/// GD30 and GD31 of GZ32l: how a render past its budget runs. A storing
/// fragment program with a loop runs in parts from the start; one that
/// does not store runs whole, then in parts after a refusal; a vertex
/// program that stores, a render whose only loops are vertex programs and a
/// fragment program that reads other pixels of its tile (G86 of card #2957)
/// are never split. A probe runs in parts from the start over many pixels, and
/// whole over few (G2511).
#[test]
fn a_render_runs_in_parts_after_a_refusal_from_the_start_or_never() {
    use super::draw::{Plan, RenderParts};
    use super::probe_set_tests::{a_draw, shader};
    let plan = |vs_steps: bool, vs_stores: bool, fs_steps: bool, fs_stores: bool| {
        let mut vs = shader(false, false);
        vs.steps = vs_steps;
        vs.stores = vs_stores;
        let mut fs = shader(false, false);
        fs.steps = fs_steps;
        fs.stores = fs_stores;
        fs.writes_memory = fs_stores;
        Plan {
            shaders: vec![vs, fs],
            draws: vec![a_draw(0, 1)],
            zs: None,
            occlusion_base: 0,
            places: Vec::new(),
        }
    };
    let never = |p: RenderParts| matches!(p, RenderParts::Never(_));
    assert_eq!(
        plan(false, false, true, true).render_parts(1, false),
        RenderParts::FromTheStart
    );
    assert_eq!(
        plan(false, false, true, false).render_parts(1, false),
        RenderParts::AfterRefusal
    );
    // G2650: a memory barrier alone is a store of the host's, and the render can
    // start again.
    let mut barrier = plan(false, false, true, true);
    barrier.shaders[1].writes_memory = false;
    assert_eq!(
        barrier.render_parts(cdm::MAX_BARRIER_PIXELS, false),
        RenderParts::AfterRefusal
    );
    assert_eq!(
        barrier.render_parts(cdm::MAX_BARRIER_PIXELS + 1, false),
        RenderParts::FromTheStart
    );
    // Nor does the renderer order its primitives.
    assert!(!barrier.split(&barrier.draws[0]));
    assert!(plan(false, false, true, true).split(&a_draw(0, 1)));
    assert!(never(
        plan(true, false, false, false).render_parts(1, false)
    ));
    assert!(never(plan(false, true, true, false).render_parts(1, false)));
    // G2511: a probe over many pixels.
    for stores in [true, false] {
        let probe = |pixels| plan(false, false, true, stores).render_parts(pixels, true);
        assert!(never(probe(cdm::MAX_PROBE_PART_PIXELS)));
        assert_eq!(
            probe(cdm::MAX_PROBE_PART_PIXELS + 1),
            RenderParts::FromTheStart
        );
    }
    // The read of the tile alone decides, with a store and without one, and
    // also when another draw of the render has the loop.
    for stores in [true, false] {
        let mut one = plan(false, false, true, stores);
        one.shaders[1].tile_copies = vec![0];
        let mut two = plan(false, false, true, stores);
        let mut reader = shader(false, false);
        reader.tile_copies = vec![0];
        two.shaders.push(reader);
        two.draws.push(a_draw(0, 2));
        for p in [one, two] {
            let RenderParts::Never(why) = p.render_parts(1, false) else {
                panic!("a render that reads its tile ran in parts");
            };
            assert!(why.contains("pixels of its tile"), "{why}");
        }
    }
}

/// The main part of Mesa's compute blit (`block_tests.rs` of
/// `vmlab-hv-agx`): it samples ts0, stores the block with `st_tile`, and
/// writes ts2 with `imgwblk`.
fn blit_main() -> Vec<u8> {
    const BLIT: &str = "f2051004f20911040e05c286580000000e09c4a658000000be8d0a242400\
                        3a91c602198c0100be8d0a4424003a95c622198e01003111480000620f01\
                        f20d3000f22131007e24860880007e2690088000380009111204f8048000\
                        68001202d0600cd0604c620000005208c10000000e0d446658000000\
                        0e09424658000000620500000000b1848480024a00000a00520e000000008800";
    let digits: Vec<u8> = BLIT.bytes().filter(u8::is_ascii_hexdigit).collect();
    let byte = |p: &[u8]| u8::from_str_radix(std::str::from_utf8(p).unwrap(), 16).unwrap();
    digits.chunks(2).map(byte).collect()
}

/// The place of the `smpf` of [`blit_main`], and its 8 bytes.
fn blit_smpf(main: &[u8]) -> std::ops::Range<usize> {
    const SMPF: [u8; 8] = [0x31, 0x11, 0x48, 0x00, 0x00, 0x62, 0x0f, 0x01];
    let at = main.windows(8).position(|w| w == SMPF).unwrap();
    at..at + 8
}

/// Two places of an image for [`run_blit`].
pub(super) const BLIT_IMAGES: [u64; 2] = [
    super::fuzzing::UVA + 5 * super::uat::PAGE,
    super::fuzzing::UVA + 6 * super::uat::PAGE,
];

/// Launch one group of `local` threads of the program `main`, a form of
/// [`blit_main`], under the `USC Shared` layout `layout`: ts0 is a texture
/// of `size` by `size` RGBA8 pixels at `src` and ts2 the like image at `dst`.
fn run_blit(
    main: &[u8],
    layout: u8,
    local: [u32; 3],
    [src, dst]: [u64; 2],
    size: u32,
) -> Result<Vec<super::compute::Dispatch>, String> {
    let scene = super::fuzzing::Scene::new();
    let view = (super::texture::Dimension::D2, 1);
    let job = blit_job(&scene, main, layout, local, [src, dst], size, view, false);
    dispatches_of(&scene, &job)
}

/// What the launches of `job` in `scene` hand to the device.
fn dispatches_of(
    scene: &super::fuzzing::Scene,
    job: &super::queue::Job,
) -> Result<Vec<super::compute::Dispatch>, String> {
    let mut users = super::uat::UserVm::new(scene.memory.clone(), super::fuzzing::TTBS);
    users.bind(super::fuzzing::VM_SLOT).unwrap();
    let mut r = Recorder::default();
    super::compute::run(job, &mut users, &mut r, &mut Default::default()).map(|()| r.dispatches)
}

/// The shape of the texture of [`blit_job`], of `layers` layers.
pub(super) fn blit_shape(size: u32, layers: u32) -> super::miptree::Shape {
    use super::miptree::{Element, Shape, Tiling};
    Shape {
        tiling: Tiling::Gpu,
        element: Element::pixel(4),
        width: size,
        height: size,
        layers,
        mipmapped: false,
        mipmapped_z: false,
        min_levels: 0,
        stride_levels: 0,
        linear_stride: 0,
        linear_layer_stride: 0,
        page_aligned_layers: false,
        compressed: false,
        samples: 1,
    }
}

/// The job of [`run_blit`] in `scene`. ts0 has the dimension and the layers of
/// `view`. With `texels` its sampler takes coordinates in texels, with a linear
/// filter, and the blit's scale is 1 and its offset 0.5: thread (x, y) samples
/// at (x + 0.5, y + 0.5).
#[allow(clippy::too_many_arguments)]
pub(super) fn blit_job(
    scene: &super::fuzzing::Scene,
    main: &[u8],
    layout: u8,
    local: [u32; 3],
    [src, dst]: [u64; 2],
    size: u32,
    view: (super::texture::Dimension, u32),
    texels: bool,
) -> super::queue::Job {
    use super::cmdbuf::by_name;
    use super::fuzzing;
    use super::image::{WrittenImage, encode_pbe};
    use super::queue::{Job, pipe};
    use super::target::{encode_texture_word, encode_uniform_word, usc};
    use super::texture::{Dimension, Texture, encode_texture};
    use super::uat::PAGE;
    use vm_memory::{Bytes, GuestAddress};
    let write = |va: u64, bytes: &[u8]| {
        scene
            .memory
            .write_slice(bytes, GuestAddress(fuzzing::user_phys(va)))
            .unwrap();
    };
    let stream = fuzzing::UVA + 2 * PAGE;
    let words = fuzzing::UVA + 3 * PAGE;
    let code = words + 0x100;
    let set = fuzzing::UVA + 4 * PAGE;
    let job = Job {
        pipe: pipe::COMPUTE,
        command: 0,
        vm_slot: fuzzing::VM_SLOT,
        stream,
        usc_base: fuzzing::UVA,
        attachments: Vec::new(),
        fragment: None,
        sampler_heap: 0,
        sampler_count: 0,
        layers: 1,
    };
    let texture = |address, (dimension, layers)| Texture {
        dimension,
        channels: 0x28,
        kind: 0,
        swizzle: [0, 1, 2, 3],
        srgb: false,
        first_level: 0,
        last_level: 0,
        address,
        acceleration: None,
        sparse: false,
        shape: blit_shape(size, layers),
    };
    let mut samplers = encode_texture_word(1, 1, set + 0x100);
    samplers[0] = usc::SAMPLER;
    let mut list = vec![usc::SHARED, 0x01 | (layout << 2), 0x10, 0x10];
    list.extend_from_slice(&encode_texture_word(0, 1, set));
    list.extend_from_slice(&encode_texture_word(2, 1, set + 0x40));
    list.extend_from_slice(&samplers);
    list.extend_from_slice(&encode_uniform_word(0, 20, set + 0x200));
    list.extend_from_slice(&[usc::SHADER, 0]);
    list.extend_from_slice(&((code - fuzzing::UVA) as u32).to_le_bytes());
    list.extend_from_slice(&[usc::REGISTERS, 0x01, 0, 0, usc::NO_PRESHADER, 0]);
    write(words, &list);
    write(code, main);
    write(set, &encode_texture(&texture(src, view)));
    let image = WrittenImage::from_texture(&texture(dst, (Dimension::D2, 1))).unwrap();
    write(set + 0x40, &encode_pbe(&image));
    write(
        set + 0x100,
        &by_name("Sampler").pack(&[
            ("Maximum LOD", 0),
            ("Maximum anisotropy", 1),
            ("Magnify", texels.into()),
            ("Minify", texels.into()),
            ("Pixel coordinates", texels.into()),
        ]),
    );
    if texels {
        let words = [0.0, 0.0, 0.0, 0.5, 1.0f32].map(|v: f32| [v.to_le_bytes(); 2].concat());
        write(set + 0x200, &words.concat());
    }
    let mut s = Stream::new();
    s.first_barrier();
    let launch = s.words.len();
    s.direct(local, local).barrier().terminate();
    s.words[launch + 4..launch + 8].copy_from_slice(&pack(
        "CDM Launch Word 1",
        &[("Pipeline", words - fuzzing::UVA)],
    ));
    write(stream, &s.words);
    job
}

/// The blit with the `dim` of its `smpf` made `dim`, whose third coordinate is
/// `third`: the bits of a layer or of a z.
pub(super) fn blit_main_of(dim: &str, third: u32) -> Vec<u8> {
    let mut main = blit_main();
    let at = blit_smpf(&main);
    let program = vmlab_hv_agx::program::from_parts(&main, None).unwrap();
    let smpf = program.main.iter().find(|i| i.offset == at.start).unwrap();
    // `ldimm` of 32 bits into the register after the two coordinates.
    let register = smpf.srcs[3].value as u8 + 4;
    let names = vmlab_hv_agx::isa::DIM.iter();
    let dim = names.clone().find(|(_, n)| *n == dim).unwrap().0 as u8;
    main[at.start + 5] = main[at.start + 5] & !7 | dim;
    let mut ldimm = vec![0x62, register << 1 | 1];
    ldimm.extend(third.to_le_bytes());
    main.splice(at.start..at.start, ldimm);
    main
}

/// The blit whose `smpf` takes the numbers of its texture and of its sampler
/// from registers: `ts<texture>` and `ss1`.
pub(super) fn blit_main_by_register(texture: u8) -> Vec<u8> {
    let mut main = blit_main();
    // `ldimm r6l, texture`, `ldimm r6h, 1`, `smpf r4.., r6l, r6h, ^r4, 0, 2d`.
    let mut code = vec![0x62, 0x18, texture, 0, 0x62, 0x1a, 1, 0];
    code.extend([0x31, 0x11, 0x48, 0, 0x4c, 0x62, 0x0f, 0x4d]);
    main.splice(blit_smpf(&main), code);
    main
}

/// The blit with two samples through `ss1` for its one, at the same place: the
/// red and green of `ts0` in 2D, and as blue and alpha the red and green of
/// `ts1` in `dim`, whose third coordinate is `third`.
pub(super) fn blit_main_of_two(dim: u8, third: u32) -> Vec<u8> {
    let mut main = blit_main();
    // `ldimm r6, third`.
    let mut code = vec![0x62, 0x19];
    code.extend(third.to_le_bytes());
    // `smpf r6_r7, ts1, ss1, r4` and `smpf r4_r5, ts0, ss1, ^r4`, both `xy`.
    code.extend([0x31, 0x19, 0x08, 0, 1, 0x60 | dim, 0x03, 0x01]);
    code.extend([0x31, 0x11, 0x48, 0, 0, 0x62, 0x03, 0x01]);
    main.splice(blit_smpf(&main), code);
    main
}

/// The job of [`blit_main_of_two`] in `scene`: `ts0` is the layer 0 and `ts1`
/// the whole of the `size` by `size` picture of `view` at `src`. Thread (x, y)
/// samples both at (x + `offset`, y + `offset`) texels through `sampler`.
pub(super) fn two_views_job(
    scene: &super::fuzzing::Scene,
    main: &[u8],
    images: [u64; 2],
    size: u32,
    view: (super::texture::Dimension, u32),
    sampler: &[u8],
    offset: f32,
) -> super::queue::Job {
    use super::fuzzing::{UVA, user_phys};
    use super::texture::{Dimension, decode_texture, encode_texture};
    use super::uat::PAGE;
    use vm_memory::{Bytes, GuestAddress};
    let job = blit_job(scene, main, 0x2f, [32, 32, 1], images, size, view, true);
    let set = UVA + 4 * PAGE;
    let memory = &scene.memory;
    let write = |va: u64, bytes: &[u8]| {
        let at = GuestAddress(user_phys(va));
        memory.write_slice(bytes, at).unwrap();
    };
    let mut layered = [0u8; 24];
    let at = GuestAddress(user_phys(set));
    memory.read_slice(&mut layered, at).unwrap();
    let mut flat = decode_texture(&layered).unwrap();
    flat.dimension = Dimension::D2;
    flat.shape.layers = 1;
    write(set, &encode_texture(&flat));
    write(set + 24, &layered);
    // The word of `ts0`, the first after the `USC Shared` one, of two slots.
    let word = super::target::encode_texture_word(0, 2, set);
    write(UVA + 3 * PAGE + 4, &word);
    write(set + 0x100, sampler);
    write(set + 0x218, &[offset.to_le_bytes(); 2].concat());
    job
}

/// G2274 (card #3580): one sampler slot of a kernel for a 2D view and for an
/// array or a 3D one is two samplers of the host, of texels and of normalised
/// coordinates. With a cube it is refused by name.
#[test]
fn a_sampler_slot_of_a_kernel_for_two_kinds_of_view_is_two_host_samplers() {
    use super::fuzzing::Scene;
    use super::texture::Dimension;
    use vmlab_hv_agx::translate::{SAMPLER_BINDING, SECOND_SAMPLER_BINDING};
    let run = |dim, dimension, layers| {
        let scene = Scene::new();
        let main = blit_main_of_two(dim, 0);
        let sampler = super::cmdbuf::by_name("Sampler")
            .pack(&[("Maximum anisotropy", 1), ("Pixel coordinates", 1)]);
        let view = (dimension, layers);
        let job = two_views_job(&scene, &main, BLIT_IMAGES, 13, view, &sampler, 0.5);
        dispatches_of(&scene, &job)
    };
    for (dim, dimension) in [(3, Dimension::D2Array), (5, Dimension::D3)] {
        let d = run(dim, dimension, 4).unwrap();
        let samplers = d[0].sampled.samplers.iter();
        let got: Vec<_> = samplers
            .map(|s| (s.binding, s.sampler.unnormalised))
            .collect();
        let want = [
            (SAMPLER_BINDING + 1, false),
            (SECOND_SAMPLER_BINDING + 1, true),
        ];
        assert_eq!(got, want);
    }
    let why = run(6, Dimension::Cube, 6).unwrap_err();
    assert!(why.contains("unnormalised"), "{why}");
}

/// G523 of macos-m1 (card #3046): a kernel samples an array and a 3D picture
/// with coordinates in texels, as one does while a Quick Look opens. The module
/// divides them by the size of the picture, the layer stays, and the host's
/// sampler is one of normalised coordinates. A plain 2D picture keeps both, and
/// a cube is refused by name.
#[test]
fn a_kernel_samples_an_array_and_a_3d_picture_in_texels() {
    use super::fuzzing::Scene;
    use super::texture::Dimension;
    use std::cell::RefCell;
    use vmlab_hv_agx::exec::{self, DeviceMemory, Sample, SampleKind};
    const SIZE: u32 = 16;
    const LAYERS: u32 = 4;
    #[derive(Default)]
    struct Unit(RefCell<Vec<Vec<f32>>>);
    impl DeviceMemory for Unit {
        fn read(&self, _: u64) -> Option<u32> {
            None
        }
        fn write(&mut self, _: u64, _: u32) -> bool {
            false
        }
        fn write_texel(&mut self, _: u32, _: [u32; 3], _: [u32; 4]) -> bool {
            true
        }
        fn sample(&self, q: &Sample) -> Option<[u32; 4]> {
            if q.kind == SampleKind::Size {
                return Some([SIZE, SIZE, LAYERS, 0]);
            }
            self.0.borrow_mut().push(q.coord.clone());
            Some([0; 4])
        }
    }
    let run = |dim: &str, dimension, third| {
        let scene = Scene::new();
        let main = blit_main_of(dim, third);
        let layers = match dim {
            "2d" => 1,
            "cube" => 6,
            _ => LAYERS,
        };
        let view = (dimension, layers);
        let job = blit_job(
            &scene,
            &main,
            0x2f,
            [32, 32, 1],
            BLIT_IMAGES,
            SIZE,
            view,
            true,
        );
        dispatches_of(&scene, &job)
    };
    let z = 1.5f32.to_bits();
    for (dim, dimension, third, over, last) in [
        ("2d", Dimension::D2, 0, 1.0, None),
        ("2d_array", Dimension::D2Array, 2, 16.0, Some(2.0)),
        ("3d", Dimension::D3, z, 16.0, Some(1.5 / LAYERS as f32)),
    ] {
        let d = run(dim, dimension, third).unwrap_or_else(|e| panic!("{dim}: {e}"));
        let [d] = &d[..] else {
            panic!("{dim}: {} dispatches", d.len());
        };
        let [s] = &d.sampled.samplers[..] else {
            panic!("{dim}: {} samplers", d.sampled.samplers.len());
        };
        assert_eq!(s.sampler.unnormalised, dim == "2d", "{dim}");
        let uniforms: Vec<u32> = d
            .uniforms
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| u32::from_le_bytes(*b))
            .collect();
        let grid = exec::Grid {
            groups: [1; 3],
            local: [32, 32, 1],
            limit: None,
        };
        let mut push = vec![0; (vmlab_hv_agx::translate::KERNEL_PUSH_BYTES / 4) as usize];
        for (c, g) in [32, 32, 1].into_iter().enumerate() {
            push[4 + 2 * c] = g;
        }
        let mut unit = Unit::default();
        exec::dispatch(&d.spirv, &grid, &uniforms, &push, &mut unit).unwrap();
        let asked = unit.0.into_inner();
        assert_eq!(asked.len(), 32 * 32, "{dim}");
        for (i, got) in asked.iter().enumerate() {
            let (x, y) = ((i % 32) as f32 + 0.5, (i / 32) as f32 + 0.5);
            let mut want = vec![x / over, y / over];
            want.extend(last);
            assert_eq!(*got, want, "{dim}: thread {i}");
        }
    }
    let why = run("cube", Dimension::Cube, z).unwrap_err();
    assert!(why.contains("unnormalised"), "{why}");
}

/// G511 of macos-m1 (card #3046), mark TR: each layout of an imageblock has a
/// block of its size, also when the group is smaller than the block (G2401, card
/// #3597). A larger group is refused by name. The layouts are
/// those that the guest's Metal gives our own kernels `kernel_block_*` of
/// `hv/scripts/macos-m1-pictures`.
#[test]
fn a_block_of_each_imageblock_layout_has_its_size() {
    let main = blit_main();
    let run = |layout, local| run_blit(&main, layout, local, BLIT_IMAGES, 32);
    for (layout, w, h) in [
        (0x3f, 32u32, 16u32),
        (0x3e, 16, 32),
        (0x36, 16, 16),
        (0x16, 16, 8),
        (0x12, 8, 16),
        (0x1a, 8, 8),
        (0x0a, 8, 4),
        (0x03, 4, 4),
    ] {
        // The rule of the two fields that gives 0xa its size (G2069).
        let gray = |n: u32| (n ^ n >> 1) as u8;
        let area = (w * h).ilog2() - 4;
        assert_eq!(layout, gray(area) << 3 | gray(w.ilog2()), "{layout:#x}");
        let one = run(layout, [w, h, 1]).unwrap();
        assert_eq!((one.len(), one[0].local_bytes), (1, w * h * 16));
        let part = [w / 2 + 1, h / 2 + 2, 1];
        let part = run(layout, part).unwrap();
        assert_eq!(part[0].local_bytes, w * h * 16, "{layout:#x}");
        let why = run(layout, [h, w + 1, 1]).unwrap_err();
        assert!(why.contains("(G511)"), "{layout:#x}: {why}");
    }
}

/// G2401 (card #3597), mark TR: a kernel with a block has the local memory that
/// its `USC Shared` word names too. The first program is the blit after a
/// store into local memory, `lstore r8..r9, r10l, 0, stride1, i16, xyzw`. The
/// word of [`blit_job`] names 4096 bytes.
#[test]
fn a_kernel_with_a_block_has_its_local_memory_too() {
    let stores = [&[0x29, 0x20, 0x14, 0x01, 0xf4, 0x81][..], &blit_main()].concat();
    let run = |main: &[u8]| run_blit(main, 0x2f, [20, 20, 1], BLIT_IMAGES, 32).unwrap();
    let (with, without) = (run(&stores), run(&blit_main()));
    assert_eq!(without[0].local_bytes, 32 * 32 * 16);
    assert_eq!(with[0].local_bytes, 32 * 32 * 16 + 0x1000);
}

/// G2070 of macos-m1 (card #3484), mark TR: the layout 0x26, whose block holds a
/// group of 2x2. A larger group is refused by name.
#[test]
fn a_block_of_the_layout_0x26_holds_a_group_of_2_by_2() {
    let main = blit_main();
    let run = |layout, local| run_blit(&main, layout, local, BLIT_IMAGES, 32);
    for local in [[2, 2, 1], [1, 2, 1], [1, 1, 1]] {
        let one = run(0x26, local).unwrap();
        assert_eq!(one[0].local_bytes, 2 * 2 * 16, "{local:?}");
    }
    for local in [[3, 2, 1], [2, 3, 1]] {
        let why = run(0x26, local).unwrap_err();
        assert!(why.contains("(G511)"), "{why}");
    }
}

/// G2568 of macos-m1 (card #3638), mark TR: the layout 0x22, whose block holds a
/// group of 4x2, so also the 3x2 one of a level of a texture. A larger group is
/// refused by name.
#[test]
fn a_block_of_the_layout_0x22_holds_a_group_of_4_by_2() {
    let main = blit_main();
    let run = |layout, local| run_blit(&main, layout, local, BLIT_IMAGES, 32);
    for local in [[4, 2, 1], [3, 2, 1], [2, 1, 1]] {
        let one = run(0x22, local).unwrap();
        assert_eq!(one[0].local_bytes, 4 * 2 * 16, "{local:?}");
    }
    for local in [[5, 2, 1], [3, 3, 1]] {
        let why = run(0x22, local).unwrap_err();
        assert!(why.contains("(G511)"), "{why}");
    }
}

/// G2059 of macos-m1 (card #3484), mark TR: a kernel whose `imgwblk` takes its
/// level from a register writes the levels that the descriptor names, each by
/// address. The program is Mesa's compute blit with a `mov r5h, u0h` before the
/// write, over a 32 by 32 image of 6 levels of which the descriptor names
/// `named`. An image of one level has no other. G2067: a 3D image of 8 slices
/// has its levels with half the slices each.
#[test]
fn a_block_write_at_a_computed_level_is_by_address_with_each_named_level() {
    use super::image::{self, WrittenImage, encode_pbe};
    use vm_memory::{Bytes, GuestAddress};
    let mut main = blit_main();
    let whole = vmlab_hv_agx::program::from_parts(&main, None).unwrap().main;
    let at = whole
        .iter()
        .find(|i| i.op == vmlab_hv_agx::isa::Op::Imgwblk)
        .unwrap()
        .offset;
    main[at + 3] = 0x0b;
    main.splice(at..at, [0x7e, 0x16, 0x01, 0x09, 0x80, 0x00]);
    use super::texture::Dimension;
    let mut volume = main.clone();
    volume[at + 6 + 5] = 0x4d;
    let run_view = |main: &[u8], view: (Dimension, u32), mipmapped: bool, named: u8| {
        let scene = super::fuzzing::Scene::new();
        let job = blit_job(
            &scene,
            main,
            0x2f,
            [32, 32, 1],
            BLIT_IMAGES,
            32,
            (Dimension::D2, 1),
            false,
        );
        let set = super::fuzzing::UVA + 4 * super::uat::PAGE + 0x40;
        let set = GuestAddress(super::fuzzing::user_phys(set));
        let mut pbe = vec![0u8; 24];
        scene.memory.read_slice(&mut pbe, set).unwrap();
        let (image, _) = image::decode_written(&pbe).unwrap();
        let (dimension, layers) = view;
        let shape = super::miptree::Shape {
            layers,
            mipmapped,
            mipmapped_z: dimension == Dimension::D3,
            ..image.shape
        };
        let mut pbe = encode_pbe(&WrittenImage {
            dimension,
            shape,
            ..image
        });
        // The count of the levels less 1, bits 104 to 107.
        pbe[13] = pbe[13] & 0xf0 | (named - 1);
        scene.memory.write_slice(&pbe, set).unwrap();
        let (image, _) = image::decode_written(&pbe).unwrap();
        let later = image::later_levels(&pbe, &image).unwrap();
        let tree = image.miptree().unwrap();
        let depths: Vec<u32> = later.iter().map(|v| v.extent(&tree).0.depth).collect();
        let later: Vec<u32> = later.iter().map(|v| v.level).collect();
        let dispatches = dispatches_of(&scene, &job).unwrap();
        let d = &dispatches[0];
        (later, depths, d.by_address, d.spirv.len())
    };
    let run = |mipmapped, named| {
        let (later, _, by_address, words) = run_view(&main, (Dimension::D2, 1), mipmapped, named);
        (later, by_address, words)
    };
    let (later, by_address, three) = run(true, 3);
    assert_eq!((later, by_address), (vec![1, 2], true));
    let (later, by_address, six) = run(true, 6);
    assert_eq!((later, by_address), (vec![1, 2, 3, 4, 5], true));
    assert!(six > three);
    let (later, by_address, _) = run(false, 1);
    assert_eq!((later, by_address), (vec![], false));
    let (later, depths, by_address, _) = run_view(&volume, (Dimension::D3, 8), true, 4);
    assert_eq!(
        (later, depths, by_address),
        (vec![1, 2, 3], vec![4, 2, 1], true)
    );
}

/// G514 of macos-m1 (card #3046), mark TR: an `imgwblk` that rounds toward
/// zero (bit 53), as the Metal compiler of the guest writes it, reaches its
/// image by address, where the module rounds, as an `imgw` does (G441).
#[test]
fn a_block_write_that_rounds_toward_zero_is_by_address() {
    let mut main = blit_main();
    let whole = vmlab_hv_agx::program::from_parts(&main, None).unwrap().main;
    let at = whole
        .iter()
        .find(|i| i.op == vmlab_hv_agx::isa::Op::Imgwblk)
        .unwrap()
        .offset;
    let run = |main: &[u8]| run_blit(main, 0x2f, [32, 32, 1], BLIT_IMAGES, 32).unwrap();
    assert!(!run(&main)[0].by_address);
    main[at + 53 / 8] |= 1 << (53 % 8);
    let rounded = run(&main);
    assert!(rounded[0].by_address && rounded[0].stores);
}

/// G71 of macos-m1 (card #2944): `rw` on a kernel's sample is Mesa's
/// "Read/write image (affects caching)", so the launch is one that samples
/// the texture, after a wait. The renderer samples a copy taken before the
/// launch. An image that the kernel itself writes is taken when every
/// sample is before the writes of its thread, and refused by name when a
/// thread samples it after a write. The program is Mesa's compute blit
/// (`block_tests.rs` of `vmlab-hv-agx`) with bit 43 of its `smpf` set: it
/// samples ts0 and then writes ts2. The refused one repeats the sample
/// before its `stop`.
#[test]
fn a_kernels_sample_with_rw_reads_an_image_as_the_launch_found_it() {
    let [src, dst] = BLIT_IMAGES;
    let mut main = blit_main();
    let at = blit_smpf(&main);
    main[at.start + 5] |= 1 << 3;
    let run = |main: &[u8], images| run_blit(main, 0x2f, [32, 32, 1], images, 32);

    let dispatches = run(&main, [src, dst]).unwrap();
    let [d] = &dispatches[..] else {
        panic!("{} dispatches", dispatches.len());
    };
    assert!(d.samples() && !d.by_address);
    assert_eq!(d.sampled.textures[0].texture.address, src);
    assert_eq!((d.images.len(), d.images[0].written), (1, true));

    let in_place = run(&main, [src, src]).unwrap();
    assert_eq!(in_place.len(), 1);
    assert_eq!(in_place[0].sampled.textures[0].texture.address, src);
    assert_eq!(in_place[0].images[0].image.address, src);

    let stop = main.len() - 2;
    let sample = main[at].to_vec();
    main.splice(stop..stop, sample);
    assert_eq!(run(&main, [src, dst]).unwrap().len(), 1);
    let why = run(&main, [src, src]).unwrap_err();
    assert!(
        why.contains("texture 0: a sample with rw after a write of an image"),
        "{why}"
    );
}

/// G70 of macos-m1 (card #2944): a kernel with an `st_tile` under the
/// Vertex/compute layout (0x24) has a block in its shared memory. A group
/// of one thread into an image of one pixel is taken as under the 32x32
/// layout (0x2f). A larger group or a larger image is refused by name: no
/// word gives the size of the block. The program is Mesa's compute blit.
#[test]
fn a_block_under_the_vertex_compute_layout_is_one_texel_or_refused() {
    let main = blit_main();
    let run = |layout, local, size| run_blit(&main, layout, local, BLIT_IMAGES, size);
    let one = run(0x24, [1, 1, 1], 1).unwrap();
    assert_eq!((one.len(), one[0].local_bytes), (1, 16));
    for (local, size, part) in [
        ([32, 32, 1], 32, "in a group of 32 by 32 by 1"),
        ([1, 1, 1], 32, "into an image of 32 by 32"),
    ] {
        let why = run(0x24, local, size).unwrap_err();
        assert!(why.contains(part) && why.contains("(G70)"), "{why}");
    }
}

/// G2561 (card #3640), mark TR: the kernel over the tiles of a pass. Its list has
/// one entry, which names the two words that begin a launch, and the grid is the
/// pass in whole tiles. Another entry, or an empty pass, is refused by name.
#[test]
fn a_tile_kernel_runs_over_whole_tiles_of_its_pass() {
    const LIST: u64 = BASE + 0x2000;
    let mut m = Memory::new();
    let words = [
        pack(
            "CDM Launch Word 0",
            &[
                ("Uniform register count", 64),
                ("Texture state register count", 8),
            ],
        ),
        pack("CDM Launch Word 1", &[("Pipeline", PIPELINE)]),
    ];
    m.at(WORDS, &words.concat());
    let launch = |m: &Memory, size| cdm::tile_launch(&mut m.reader(), LIST, size, (32, 32));
    m.at(LIST, &(WORDS << 22 | 0x202e).to_le_bytes());
    let l = launch(&m, [50, 38]).unwrap();
    assert_eq!((l.at, l.pipeline), (WORDS, PIPELINE));
    assert_eq!((l.counts.uniforms, l.counts.textures), (64, 8));
    let grid = m.grid(&l).unwrap();
    assert_eq!((grid.global, grid.groups()), ([64, 64, 1], [2, 2, 1]));
    m.at(LIST, &(WORDS << 22 | 0x202f).to_le_bytes());
    let why = launch(&m, [50, 38]).unwrap_err();
    assert!(why.contains("0x202f below its address"), "{why}");
    m.at(LIST, &((BASE + 0x10_0000) << 22 | 0x202e).to_le_bytes());
    assert!(launch(&m, [50, 38]).is_err());
}
