# vmlab-disk design: imago vs own qcow2

Decision: own implementation, written from the qcow2 spec.

## Spike: can imago carry internal snapshots and vmstate?

No. Evidence from reading imago 0.2.6 (MIT) from crates.io:

- The qcow2 header fields `nb_snapshots` and `snapshots_offset` are parsed
  read-only. `src/qcow2/metadata.rs` wraps them in `check_field!` with the
  upstream comment `// TODO: Should be mutable`. There is no code anywhere in
  the crate that writes a snapshot table entry, allocates a snapshot L1 table,
  or adjusts refcounts for shared clusters.
- The public API surface (`src/format/access.rs` and its sync wrappers) has
  read/write/discard/resize/mapping operations only. There is no
  snapshot-create/apply/delete entry point at all.
- "vmstate" does not appear anywhere in the crate: no matches for `vmstate`,
  `vm_state`, or reading a snapshot's L1. imago cannot even *read* a snapshot
  view, let alone write one.

Extending it cleanly from outside is not possible: snapshot writes need
mutable header fields, refcount updates against the shared-cluster allocator,
and L1/L2 table writes — all private to imago's `Qcow2` driver (its refcount,
allocation and cache modules expose nothing public). We would have to fork
imago and grow a second snapshot engine inside its async storage-trait
architecture, and then still answer for vmstate ourselves. The spec's deciding
factor (how cleanly imago takes snapshot-table and vmstate writes) answers
itself: it does not, at any level.

imago also pulls a large dependency surface (async infrastructure, storage
driver traits) that this crate does not otherwise need.

## Own implementation: grounding

Written from `docs/interop/qcow2.txt` (the spec text in QEMU's tree, QEMU 11.2
rendering), with QEMU used black-box to pin down details the spec leaves open.
Observations from a throwaway VM (`savevm` via QMP on a 10 MiB qcow2, 64 KiB
clusters, QEMU 11.1.2):

- The vmstate is stored like guest data starting at the first L1 entry that
  describes no regular guest cluster: for a 10 MiB disk (one L1 entry of a
  512 MiB span) the vmstate occupies L1 entry 1, i.e. guest offset
  `ceil(size / l2_span) * l2_span`. QEMU grows the *active* L1 to cover it
  (l1_size 1 → 2).
- After `savevm`, QEMU punches the vmstate out of the active layer: the active
  L1's vmstate entry is COWed to a fresh L2 whose entries are zero-flag
  descriptors (`0x1`), dropping the active references to the vmstate clusters
  while the snapshot's L1 keeps them.
- After `qemu-img snapshot -a`, the active L1 points at the snapshot's L2
  (shared, copied bit cleared); the vmstate is readable through the active
  layer until the next snapshot replaces it.
- Snapshot table entries carry `extra_data_size = 24` (vm_state_size_large,
  disk size, icount = 0); ids are increasing decimal strings starting at "1".
- `qemu-img commit -d` copies the top's allocated clusters into its backing
  and leaves the top image untouched.
- `qemu-img convert -l snapshot.name=… -B backing` writes only the clusters
  allocated in the source's own layer into a dest backed by `backing`.

These behaviours are reproduced in `tests/s2_qemuimg.rs` against qemu-img
itself, which is the acceptance seam (S2).

## Consequences

- Before creating a snapshot, vmlab-disk releases active vmstate clusters
  beyond the new stream, including all of them for a disk-only snapshot.
  This keeps a previous restore's longer stream out of later snapshots.
- The `DiskImage` trait in `lib.rs` is unchanged: qcow2 is one implementation
  behind it, as D8 requires.
- Writes are never compressed (deflate read support only, per the brief);
  clusters we allocate are plain, zero-flag descriptors carry the zero case.
- The refcount engine supports arbitrary `refcount_order` 0–6 so images made
  with `qemu-img create -o refcount_bits=1…64` round-trip.

## Metadata write order

A crash may keep any subset of the writes since the last sync, so the order
that matters is the order of syncs. A flush writes the refcounts (refblocks,
then the refcount table) and syncs, then writes the L2 tables, the L1 and the
header, and syncs again. A new L2 table is written whole (zeros, or a copy of
a shared table) when it is allocated, so the first sync makes it durable
before any L1 entry points at it.

A failed sync can lose writes that the image no longer holds in memory,
including guest data and evicted tables. Both direct and stepped flushes
remember a sync error for the lifetime of the open image (#2521). Later
writes and flushes fail, and close skips clearing the dirty marker.

Snapshot apply (#2485) writes a complete replacement L1 to fresh clusters,
even when the snapshot fits in the old table. The first sync covers the
replacement and its references. The header publishes the new offset, L1
length and disk size together. Only after the header sync does apply drop
the old table and its references.

The L2 cache can write a dirty table outside a flush, when a load evicts it
(card #1637). That table can map clusters whose refcounts are still in the
refblock cache, or written and not synced. The eviction writes the dirty
refcounts and syncs first, and only then writes the table. This is the
dependency QEMU's qcow2 keeps between its L2 and refcount caches, written here
from the format, not from QEMU's code.

`src/qcow2/write_order_tests.rs` records every write and sync that reaches the
file in a run whose L2 cache holds one table (each new mapping evicts the last
dirty table), with reads, a flush and a flush in steps. A reader of its own
checks that no L2 table maps a cluster, and no L1 entry points at a table,
before that cluster's refcount is durable, and that a crash after each write
(the record cut there) leaves no cluster with a reference and a refcount of 0.

A refcount that falls to 0 (a discard, a rewritten compressed cluster) is
still written in the flush's first phase, before the mapping that dropped the
reference. A crash between the two leaves a referenced cluster with a refcount
of 0 on the file. The image carries the dirty marker from its first write
until a clean close, and a writable open of a dirty image rebuilds every
refcount from the mappings (`recovery.rs`), so no cluster is handed out twice.
