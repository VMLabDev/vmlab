//! GZ33l (N1 of GZ33f): the page overlap check of a launch by ranges.
//! [`compute::spans_share_pages`] walks each table a span reaches once and
//! intersects two sorted lists of ranges, where GZ33f translated each page
//! of both spans into two hash sets. These tests compare the two on views
//! made up in tables of their own, and bound the reads of the tables that a
//! large view costs by a count, not a time.

use std::collections::HashSet;

use vm_memory::{Bytes, GuestAddress};

use super::compute::spans_share_pages;
use super::uat::{PAGE, UserVm};
use crate::GuestMemory;

const RAM: u64 = 0x8_0000_0000;
const RAM_BYTES: usize = 16 << 20;
const TTBS: u64 = RAM;
const SLOT: u32 = 1;
/// The first VA of the views.
const VA: u64 = 0x1_0000_0000;
/// Physical pages the leaves name: they need not be RAM, as a translation
/// reads no leaf page.
const PHYS: u64 = 0x40_0000_0000;
/// The most pages of a view, as in `compute.rs` (512 MiB).
const MAX_PAGES: u64 = (512 << 20) / PAGE;
const VALID: u64 = 3;
/// Past the end of RAM, for a table the walk cannot read.
const NOT_RAM: u64 = 0x10_0000_0000;

/// A user context's tables, built page by page.
struct Tables {
    memory: GuestMemory,
    l2: u64,
    next: u64,
}

impl Tables {
    fn new() -> Self {
        let memory = GuestMemory::from_ranges(&[(GuestAddress(RAM), RAM_BYTES)]).unwrap();
        let l2 = RAM + PAGE;
        memory
            .write_obj(l2 | 1, GuestAddress(TTBS + u64::from(SLOT) * 16))
            .unwrap();
        Self {
            memory,
            l2,
            next: RAM + 2 * PAGE,
        }
    }

    fn entry_at(table: u64, va: u64, shift: u32) -> u64 {
        table + ((va >> shift) & 0x7ff) * 8
    }

    /// The table below the entry of `table` for `va`, made when missing.
    fn below(&mut self, table: u64, va: u64, shift: u32) -> u64 {
        let at = Self::entry_at(table, va, shift);
        let entry: u64 = self.memory.read_obj(GuestAddress(at)).unwrap();
        if entry & 3 == VALID {
            return entry & !(PAGE - 1) & ((1 << 40) - 1);
        }
        let table = self.next;
        self.next += PAGE;
        self.memory
            .write_obj(table | VALID, GuestAddress(at))
            .unwrap();
        table
    }

    fn l0(&mut self, va: u64) -> u64 {
        let l1 = self.below(self.l2, va, 36);
        self.below(l1, va, 25)
    }

    /// Map the page of `va` to physical page `page`.
    fn map(&mut self, va: u64, page: u64) {
        let l0 = self.l0(va);
        self.memory
            .write_obj(
                (PHYS + page * PAGE) | VALID | (1 << 10),
                GuestAddress(Self::entry_at(l0, va, 14)),
            )
            .unwrap();
    }

    /// Map `count` pages from `va` to the physical pages from `page`.
    fn map_run(&mut self, va: u64, page: u64, count: u64) {
        for i in 0..count {
            self.map(va + i * PAGE, page + i);
        }
    }

    /// The level 1 entry of `va` names a table outside RAM.
    fn lose_l0(&mut self, va: u64) {
        let l1 = self.below(self.l2, va, 36);
        self.memory
            .write_obj(NOT_RAM | VALID, GuestAddress(Self::entry_at(l1, va, 25)))
            .unwrap();
    }

    fn users(&self) -> UserVm {
        UserVm::new(self.memory.clone(), TTBS)
    }
}

/// GZ33f's check as it was: each page of both spans translated, the
/// physical pages of each in a hash set.
fn old_check(users: &mut UserVm, a: (u64, u64), b: (u64, u64)) -> bool {
    let mut pages = |(start, end): (u64, u64)| -> Option<HashSet<u64>> {
        let first = start & !(PAGE - 1);
        if (end - first).div_ceil(PAGE) > MAX_PAGES {
            return None;
        }
        let mut out = HashSet::new();
        let mut at = first;
        while at < end {
            if let Ok(pa) = users.translate(SLOT, at) {
                out.insert(pa & !(PAGE - 1));
            }
            at += PAGE;
        }
        Some(out)
    };
    match (pages(a), pages(b)) {
        (Some(pa), Some(pb)) => !pa.is_disjoint(&pb),
        _ => true,
    }
}

/// The span of `pages` pages from page `at` of [`VA`].
fn span(at: u64, pages: u64) -> (u64, u64) {
    (VA + at * PAGE, VA + (at + pages) * PAGE)
}

#[test]
fn the_check_by_ranges_gives_the_answers_of_the_check_by_pages() {
    let mut t = Tables::new();
    // Disjoint views.
    t.map_run(VA, 0, 4);
    t.map_run(VA + 16 * PAGE, 100, 4);
    // A view whose first page is the last of the one before.
    t.map(VA + 32 * PAGE, 103);
    t.map_run(VA + 33 * PAGE, 200, 2);
    // One memory aliased through two virtual ranges, the second in the
    // other order and across the end of a level 0 table (32 MiB).
    t.map_run(VA + 64 * PAGE, 300, 4);
    let across = (1 << 25) / PAGE - 2;
    for i in 0..4 {
        t.map(VA + (across + i) * PAGE, 303 - i);
    }
    // A view across the end of a level 1 table (64 GiB), with a hole.
    let l1_end = (1u64 << 36) / PAGE - (VA / PAGE) - 2;
    t.map(VA + l1_end * PAGE, 500);
    t.map(VA + (l1_end + 2) * PAGE, 501);
    t.map(VA + (l1_end + 3) * PAGE, 3);
    // A view whose level 0 table is outside RAM.
    let lost = 3 * (1 << 25) / PAGE;
    t.map(VA + lost * PAGE, 2);
    t.lose_l0(VA + lost * PAGE);
    // A view of two unmapped pages.
    let unmapped = span(1000, 2);

    let half = PAGE / 2;
    let cases = [
        ("disjoint", span(0, 4), span(16, 4), false),
        ("one page in common", span(16, 4), span(32, 3), true),
        (
            "one byte of the shared page",
            (VA + 19 * PAGE + half, VA + 19 * PAGE + half + 1),
            span(32, 1),
            true,
        ),
        (
            "the shared page left out by its end",
            span(16, 3),
            span(32, 3),
            false,
        ),
        (
            "aliased through two ranges",
            span(64, 4),
            span(across, 4),
            true,
        ),
        (
            "one page of each alias",
            span(64, 1),
            span(across + 3, 1),
            true,
        ),
        (
            "aliases of other pages",
            span(64, 1),
            span(across, 3),
            false,
        ),
        (
            "unaligned spans",
            (VA + 64 * PAGE + half, VA + 65 * PAGE + 1),
            (VA + across * PAGE + 7, VA + (across + 3) * PAGE + 7),
            true,
        ),
        ("across a level 1 table", span(l1_end, 4), span(0, 5), true),
        (
            "the hole",
            (VA + (l1_end + 1) * PAGE, VA + (l1_end + 2) * PAGE),
            span(0, 4),
            false,
        ),
        (
            "a level 0 table outside RAM",
            span(lost, 1),
            span(0, 4),
            false,
        ),
        ("unmapped", unmapped, span(0, 4), false),
        ("both unmapped", unmapped, span(1010, 3), false),
        (
            "past the most pages",
            span(0, MAX_PAGES + 1),
            span(16, 1),
            true,
        ),
        ("at the most pages", span(0, MAX_PAGES), span(16, 1), true),
        (
            "at the most pages, disjoint",
            span(4, MAX_PAGES - 4),
            span(16 * 4096, 1),
            false,
        ),
    ];
    for (what, a, b, expected) in cases {
        let old = old_check(&mut t.users(), a, b);
        let new = spans_share_pages(&mut t.users(), SLOT, a, b);
        assert_eq!(old, expected, "{what}: the check by pages");
        assert_eq!(new, expected, "{what}: the check by ranges");
        assert_eq!(
            spans_share_pages(&mut t.users(), SLOT, b, a),
            expected,
            "{what}: swapped"
        );
    }
}

#[test]
fn the_check_by_ranges_agrees_with_the_check_by_pages_on_random_views() {
    let mut t = Tables::new();
    let mut seed = 0x2236_u64;
    let mut next = |n: u64| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) % n
    };
    // 600 pages of a window of 6000, across two level 0 tables, onto 80
    // physical pages: many views share one, many do not.
    let window = 6000;
    for _ in 0..600 {
        let va = VA + (1 << 25) - 3000 * PAGE + next(window) * PAGE;
        t.map(va, next(80));
    }
    let base = VA + (1 << 25) - 3000 * PAGE;
    let (mut shared, mut apart) = (0, 0);
    for _ in 0..3000 {
        let mut pick = || {
            let start = base + next(window * PAGE);
            (start, start + 1 + next(40 * PAGE))
        };
        let (a, b) = (pick(), pick());
        let old = old_check(&mut t.users(), a, b);
        assert_eq!(
            spans_share_pages(&mut t.users(), SLOT, a, b),
            old,
            "{a:x?} {b:x?}"
        );
        if old {
            shared += 1;
        } else {
            apart += 1;
        }
    }
    assert!(
        shared > 100 && apart > 100,
        "{shared} shared, {apart} apart"
    );
}

#[test]
fn a_view_of_512_mib_costs_a_read_of_each_table_and_not_a_walk_of_each_page() {
    let mut t = Tables::new();
    t.map_run(VA, 0, MAX_PAGES);
    t.map(VA + 2 * MAX_PAGES * PAGE, MAX_PAGES - 1);
    let large = span(0, MAX_PAGES);
    let other = span(2 * MAX_PAGES, 1);

    let mut users = t.users();
    assert!(spans_share_pages(&mut users, SLOT, large, other));
    // The level 2 entry, the run of 16 level 1 entries and the 16 level 0
    // tables of the large view; the three entries of the other.
    let tables = 1 + 1 + MAX_PAGES / 2048;
    assert_eq!(users.table_reads(), tables + 3);
    assert_eq!(users.cached(), 0, "the check fills no cache");

    // GZ33f's check read three entries for each page.
    let mut users = t.users();
    assert!(old_check(&mut users, large, other));
    assert_eq!(users.table_reads(), 3 * (MAX_PAGES + 1));

    // Past the most pages: shares pages with any, and reads no table of
    // that view, only the three entries of the other.
    let mut users = t.users();
    assert!(spans_share_pages(
        &mut users,
        SLOT,
        span(0, MAX_PAGES + 1),
        other
    ));
    assert_eq!(users.table_reads(), 3);
}

#[test]
fn mapped_ranges_join_adjacent_pages_and_sort_them() {
    let mut t = Tables::new();
    t.map_run(VA, 10, 3);
    t.map(VA + 3 * PAGE, 2);
    t.map(VA + 5 * PAGE, 13);
    t.map(VA + 6 * PAGE, 2);
    let mut users = t.users();
    let p = |page: u64| PHYS + page * PAGE;
    assert_eq!(
        users.mapped_ranges(SLOT, VA, VA + 7 * PAGE),
        vec![(p(2), p(3)), (p(10), p(14))]
    );
    // No table for another context, and nothing past the user VAs.
    assert!(users.mapped_ranges(2, VA, VA + PAGE).is_empty());
    assert!(
        users
            .mapped_ranges(SLOT, 1 << 39, (1 << 39) + PAGE)
            .is_empty()
    );
}

/// #2247 (N1 of GZ33l): a table base with bits 47 to 40 set, and a context
/// number in bits 63 to 48. The overlap check, the translations and the
/// walk of every page read the same tables through it, so the check sees
/// two views that alias one memory through such a base.
#[test]
fn a_table_base_with_bits_above_the_output_address_names_the_same_tables_for_every_walk() {
    let mut t = Tables::new();
    t.map_run(VA, 40, 3);
    t.map_run(VA + 16 * PAGE, 41, 2);
    let at = GuestAddress(TTBS + u64::from(SLOT) * 16);
    t.memory
        .write_obj(t.l2 | (0xab << 40) | (5 << 48) | 1, at)
        .unwrap();
    assert_eq!(super::uat::table_base(0xffab_0000_0000_4001), 0x4000);

    let mut users = t.users();
    let p = |page: u64| PHYS + page * PAGE;
    for (i, page) in [(0, 40), (1, 41), (2, 42), (16, 41), (17, 42)] {
        assert_eq!(users.translate(SLOT, VA + i * PAGE + 8), Ok(p(page) + 8));
    }
    assert_eq!(
        users.mapped_ranges(SLOT, VA, VA + 18 * PAGE),
        vec![(p(40), p(43))]
    );
    let (pages, complete) = users.pages(SLOT, 100).unwrap();
    assert!(complete);
    assert_eq!(
        pages,
        vec![
            (VA, p(40)),
            (VA + PAGE, p(41)),
            (VA + 2 * PAGE, p(42)),
            (VA + 16 * PAGE, p(41)),
            (VA + 17 * PAGE, p(42)),
        ]
    );

    // The two views alias pages 41 and 42: both checks say so.
    let (a, b) = (span(0, 3), span(16, 2));
    assert!(old_check(&mut t.users(), a, b));
    assert!(spans_share_pages(&mut t.users(), SLOT, a, b));
    assert!(spans_share_pages(&mut t.users(), SLOT, b, a));
    assert!(!spans_share_pages(&mut t.users(), SLOT, span(0, 1), b));
}
