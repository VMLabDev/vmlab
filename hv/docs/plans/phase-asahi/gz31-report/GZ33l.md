## GZ33l: the page overlap check of a launch by ranges (N1 of GZ33f, card #2236)

Codes `L1` to `L5` belong to this section. Its source is note N1 of the
review of #2225 (GZ33f). No Apple file is in the repo or in CI (C2). The
card ran on lavapipe only, in the container of MD15: no host GPU and no
lock.

**Result.** The check of GZ33f's E4 (`compute::shares_pages`) now reads
each table that a view reaches once, where it translated each page of
both views. A view of 512 MiB costs 18 reads of the tables, where it cost
3 for each of its 32,768 pages (98,304). The answers are the same: a test
compares the two checks on made-up views, and the 14 cases of C2 and C6
of GZ33d pass on lavapipe, as in GZ33f.

- **L1. The cost before.** For each pair of a held image and an image of a
  launch, at every launch, `shares_pages` translated every page of both
  views through `UserVm::translate` (three entries read for each page the
  cache does not hold, and the cache is empty at the start of each job)
  and put the physical pages into two hash sets. A view may be up to
  512 MiB (`MAX_ALIAS_PAGES`), so a launch could cost 32,768 translations
  for each view of each pair.
- **L2. The change.** `UserVm::mapped_ranges` (`uat.rs`) walks the tables
  for the whole span of a view: at each level it reads the entries the
  span covers as one run, and goes down only through valid entries. The
  leaves give the physical pages in the order of the VAs, adjacent pages
  joined, and the list is sorted and merged once. `spans_share_pages`
  (`compute.rs`) takes both lists and intersects them in one pass
  (`ranges_meet`). The rules of GZ33f stay: a page that does not map is
  left out (also one under a table outside RAM, and one past the user
  VAs), a view whose layout cannot be read or past 512 MiB shares pages
  with any, and two views at one address are `WrittenImage::aliases`'s to
  judge. The walk reads the tables and not the translation cache, as
  `UserVm::pages` does. Within a job the two hold the same pages, because
  the cache is dropped at the start of each job and fills from the tables.
  `UserVm::table_reads` counts the reads of both paths, for the tests.
- **L3. The tests** (`agx/page_overlap_tests.rs`, tables of their own, no
  clock):
  - `the_check_by_ranges_gives_the_answers_of_the_check_by_pages`: GZ33f's
    check, kept in the test, and the new one give the expected answer on
    16 pairs. Among them are disjoint views, views with one page in
    common, one memory aliased through two virtual ranges in the other
    order across the end of a level 0 table, a view across the end of a
    level 1 table with a hole, a level 0 table outside RAM, unaligned
    spans, unmapped views and the bound of 512 MiB. Each pair is also
    checked with its views swapped.
  - `the_check_by_ranges_agrees_with_the_check_by_pages_on_random_views`:
    3,000 random pairs of spans over 600 pages mapped at random onto 80
    physical pages. Both checks agree on each pair, and more than 100
    pairs fall on each side.
  - `a_view_of_512_mib_costs_a_read_of_each_table_and_not_a_walk_of_each_page`:
    a view of 32,768 pages and a view of one page cost 18 + 3 reads, where
    GZ33f's check costs 3 × 32,769. A view past the bound reads no table.
  - `mapped_ranges_join_adjacent_pages_and_sort_them`.
- **L4. The reruns.** On helios on 2026-12-14, in
  `/home/vmlab/src/stc/b2236` (the assets copied from `gpu-assets`), on
  lavapipe in its container (`vulkan-swrast` and `mesa` 1:26.3.1-3,
  `vulkan-icd-loader` 1.4.363.0-1), one start of `deqp-vk` for each case
  (`GZ28_BATCH=1`), code `5be33e2e2`. The lines are in `measure/gz33l/`.

| Run | Cases | Pass | Fail | File |
|---|---|---|---|---|
| C2 and C6 | 14 | 14 | 0 | `c2c6.txt.gz` |
| C6, three more times | 15 | 15 | 0 | `c6-again.txt.gz` |

  GZ33f's E4 row gave 14 of 14 as well. C6 failed by chance before E4
  (E3 of GZ33f), so it ran three more times.
- **L5. Not done.** The ranges of a held view are walked again for each
  launch of the job that checks it. A cache of them for the job was not
  needed: the walk costs one read for each table, about 18 for the
  largest view.

### Commands

On helios, as vmlab, `measure/gz33l/setup.sh` (`b2236/setup.sh`) makes the
work folder, the clone of the branch and the copy of the assets. Then, in
`b2236`, with `names-c26.txt` as `names-c2.txt` and `names-c6.txt` one
after the other:

```
./rerun.sh names-c26.txt c26             # measure/gz33l/rerun.sh: C2 and C6, one start a case
for i in 1 2 3; do ./rerun.sh names-c6.txt c6-$i; done
```
