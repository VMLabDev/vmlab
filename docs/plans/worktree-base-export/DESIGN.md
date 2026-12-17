# Worktree base: export on one machine, import on another

Design for card #2661 (GitHub issue #2300, item 4). A second machine takes one
to two hours to build the lab that worktree labs clone from. This design lets
the first machine write that frozen lab to one archive and the second machine
install it. It contains no code.

Codes used below: `F` finding, `D` design decision, `K` check an import makes,
`O` option, `R` risk, `C` card, `Q` decision for the operator.

Sizes of cards: `S` is up to one day, `M` is two to three days, `L` is about a
week.

## Summary

- F1: The "worktree base" is one freeze generation of the main checkout's lab
  (PRD §21.1): `.vmlab/freeze/<n>/` and `.vmlab/worktree.json`. It is plain
  files. Nothing in it is tied to the machine except two things: the absolute
  path each frozen disk names as its backing file, and a pinned TSC frequency.
- F2: A frozen VM disk is not a whole disk. It is a qcow2 overlay on a template
  disk in the template store. So an export is small (only what provisioning
  wrote), and an import needs the same template bytes on the second machine.
  A template that the second machine built itself has other bytes and does not
  fit. This is the main constraint of the design (Q1).
- F3: `vmlab template export` and `import` cannot carry a base. A template
  archive is one sealed disk with one `template.wcl`. A base is many machines,
  each with its identity (MACs, TPM, UEFI variables, state record), and named
  volumes. The archive code under them can be reused (D9).
- F4: The freeze holds no workspace ledger, so an export carries none. A
  machine built from a freeze gets a new ledger that owes a re-seed (§21.2).
  The card text names the ledger as a thing to carry. That is not needed.
- F5: The guest disks hold whatever provisioning put into them: passwords,
  domain keys, host keys, TPM-sealed secrets. An export cannot remove them. The
  archive is as sensitive as the lab itself (D6, Q4).
- F6: On Helios, a fresh Windows Server 2025 lab took 346.424 s to reach
  guest readiness. Its 1.53 GiB delta produced a 1.27 GiB archive in 18.659 s
  at zstd level 3 with four workers (C1). This measures the local write only.
- The operator answered Q1 to Q6 below. The cards are C1 to C9.

## How this was done, and what was not looked at

Read: PRD §21 and §6.2, ADR-0019, `src/freeze/` (`mod.rs`, `plan.rs`),
`src/labd/freeze_clone.rs`, `src/labd/state.rs`, `src/labd/vm.rs`,
`src/labd/container.rs`, `src/labd/workspace/ledger.rs`, `src/qemu/tsc.rs`,
`src/supervisor/backing.rs`, and the export and import of
`src/template/store.rs`.

C1 (#2672) measured one frozen lab on Helios. The original design used the
card's summary of issue #2300. The example below has no domain provisioning
and does not establish the time saved on that issue's larger lab.

## What a frozen base is on disk today

Under the main checkout's working data (`src/freeze/mod.rs:10`):

| Path | What it is | Tied to this machine |
|---|---|---|
| `worktree.json` | newest generation number and the snapshot name | no |
| `worktree-ports.json` | port slots of the family (§21.7) | yes: names local worktrees and bound ports |
| `freeze/<n>/<machine>/disk0.qcow2`, `disk-<x>.qcow2` | read-only qcow2 overlay. Its current state is the freeze point. It also holds every internal snapshot taken before the freeze | yes: the backing file is an absolute path |
| `freeze/<n>/<machine>/scratch.qcow2` | a container's writable layer, with no backing file | no |
| `freeze/<n>/<machine>/OVMF_VARS.fd`, `OVMF_VARS.boot`, `tpm-state/` | firmware variables, how they were last booted, the TPM | no |
| `freeze/<n>/<machine>/clone-source`, `firstboot.done` | the template reference and the first-boot mark | no |
| `freeze/<n>/<machine>/tsc-hz` | the pinned TSC frequency of a `tsc = "host"` VM | yes: read from this host's KVM |
| `freeze/<n>/<machine>/state.json` | the machine's record: hypervisor, MACs, a container's image pin, snapshot records | no |
| `freeze/<n>/volumes/<name>/` | the lab's named volumes | no |

Three facts follow from the code:

- F7: The backing chain of a frozen VM disk is: generation `n`, then older
  generations, then a template variant if the VM names one, then the template
  base (`src/supervisor/backing.rs:4`). Every link is an absolute path.
- F8: A container's root file system is not in the freeze. The record holds the
  image reference and the manifest digest (`image_ref`, `image_digest`), and
  the image layers are in the digest-addressed cache.
- F9: The frozen files are never written (§21.5). So an export can read them
  while the main lab and the worktree labs run.

## The design

### D1. Two verbs on `vmlab worktree`

- `vmlab worktree export [--with-templates] <archive>` runs in a frozen main checkout. It writes
  the newest generation at its freeze point. It needs no machine stopped (F9).
- `vmlab worktree import <archive>` runs in a main checkout whose lab has no
  disks and no freeze. It installs the archive as generation 1 and leaves the
  main lab at the freeze point.

Both go to the lab daemon, as `freeze` and `thaw` do, because the daemon owns
the lab's state. The import reads the template store under the store's shared
lock, as a clone does. C9 (#2694) takes the exclusive store lock for a
bundled import through commit or rollback.

C6 (#2691) sends the absolute file path as `archive` in `worktree.export`
and `worktree.import`. Both accept `--json` like freeze and thaw. The text
reports print the daemon's warnings (D6) and import notes (D8).

### D2. What the archive carries

One `tar` stream compressed with zstd, as a template archive is:

```text
base.json                      the manifest, always the first entry
<machine>/disk0.qcow2          the freeze point as one delta over the template
<machine>/disk-<x>.qcow2
<machine>/scratch.qcow2        containers
<machine>/OVMF_VARS.fd
<machine>/OVMF_VARS.boot
<machine>/tpm-state/
<machine>/clone-source
<machine>/firstboot.done
<machine>/state.json           the reduced record (D4)
volumes/<name>/
template-<index>.tar.zst       optional store archives (C9, #2694)
digests.json                   sha256 and size of every entry, always last
```

C9 (#2694) sets `with_templates: true` in the request and manifest only
for `--with-templates`. Number distinct VM template references in lexical
order from zero. Each exact version includes all installed variants in
one standard store archive. K7 counts its compressed file size and K8
covers it like a disk. Container images still use the cache or registry.

`base.json` holds what the import must know before it unpacks anything:

- `format`: an integer, `1` for this design (D8);
- `vmlab`: the version that wrote the archive, and `created`;
- `lab`: the declared lab name, and `commit`: the git commit of the checkout,
  as information for a refusal message only;
- `snapshot`: the name of the freeze point;
- for each machine: its name, its kind (VM or container), its arch, its
  source string (the content of `clone-source`, or `image_ref`), the names and
  virtual sizes of its disks, and its **backing identity**: for a VM the
  template reference `<arch>/<name>@<version>` with the variant if any and the
  sha256 of each template disk in the chain; for a container the image digest;
- the names of the volumes.

The digests are in a last entry and not in the manifest, so the export hashes
each file while it writes it and reads no file twice.

C2 (#2687) built both files as types in `src/freeze/base/`. It adds one field
to the list above: `unpacked_bytes`, the bytes of every entry once unpacked,
because K7 runs before the unpack and `digests.json` is the last entry. The
manifest's shape, as `BaseManifest` writes it:

```text
{"format": 1, "vmlab": "...", "created": "<RFC 3339>", "lab": "...",
 "commit": "...", "snapshot": "...", "unpacked_bytes": <n>,
 "machines": [{"name": "...", "kind": "vm" | "container", "arch": "...",
   "source": "...", "disks": [{"name": "disk0.qcow2", "virtual_size": <n>}],
   "backing": {"template": {"reference": "<arch>/<name>@<version>",
                            "variant": "...", "disks": ["<sha256>", ...]}}
            | {"image": {"digest": "sha256:<hex>"}}}],
 "volumes": ["..."]}
```

`digests.json` is `{"entries": [{"path": "...", "sha256": "...", "size": <n>}]}`,
each path relative and listed once. The parsers read `format` alone first
and refuse another value by K1 before they read the rest. Fields they do not
know are ignored, so a later vmlab can add one without a new format. A name
that becomes a path is one path component (a machine name is a DNS label),
and a string that can reach a message holds no control character.

The design does not say what an export does with a VM declared on no
template (`scratch`): its disk has no template under it, so it has no
backing identity. Format 1 has no form for it, and an export of such a lab
must refuse until a decision adds one.

### D3. How each disk is written

The export writes each frozen VM disk as one new qcow2 that holds the freeze
point as a delta over the template disk at the end of its chain. This does
three things in one pass:

- it collapses every generation into one file;
- it drops every internal snapshot, so no snapshot taken before the freeze
  leaves the machine, and no guest RAM of an online snapshot does;
- it gives the import one link to rebind.

For C3 (#2688), `ImageTool::collapse_frozen` uses `convert -B` without a
snapshot argument when the template directly backs the frozen disk. That
conversion copies only the top layer in vmlab-disk. For longer chains both
tools create an empty overlay on the freeze point and safely rebase it onto
the selected template disk to preserve changes from earlier generations.
Both paths then replace the backing name with `template.qcow2` (D4).
The new file is written to a temporary directory beside the
archive, so an export needs free space of about the size of the base on top of
the archive. The export never changes a frozen file.

A container's `scratch.qcow2` has no backing file. It is converted the same
way to drop its internal snapshots.

C4 (#2689) also converts VM extra disks as standalone disks. VMLab creates
them blank or from a folder (`src/labd/vm.rs`), so only the primary VM disk
gets the placeholder. C5 must expect no backing on extra and scratch disks.
The writer counts all regular files including both JSON entries for K7.
It stages beside the destination and publishes only a complete archive,
refusing an existing destination. C6 passes an absolute path to
`LabRuntime::worktree_export` and prints the one line in its `warnings` reply.

### D4. What the archive must not carry

| Left out | Why |
|---|---|
| Template disks and container image layers | They are large and the second machine gets them through the store and the registry. See Q1 |
| The backing path in each qcow2 header | It is a path on the first machine. The export writes a fixed placeholder name. The import sets the real one (D7) |
| `tsc-hz` | It is this host's frequency. The second machine pins its own at the first start. No online snapshot is exported, so nothing depends on the old pin |
| `worktree-ports.json` | It names local worktrees and local ports. The import writes a new one with the main lab's declared fixed ports in slot 0, as a freeze does |
| The generation number and older generations | The import always installs generation 1 |
| Snapshots other than the freeze point | They live in the frozen files as internal snapshots (D3). Their records are removed from `state.json`, as `worktree_record` does for a clone (`src/labd/freeze_clone.rs:441`) |
| `timed_out_run` in the record | It names a process tree in a guest that ran on the first machine |
| Capture intents (`pending_snapshots`) in the record | C2 (#2687): a half-made snapshot of the first machine. The reduced record (`freeze::base::reduced_record`) keeps the freeze point only, marked as the freeze point of generation 1, and refuses a freeze point that is missing or online |
| The main lab's overlays | They are the work done after the freeze. To export the current state, take an offline snapshot and freeze again first (Q6) |
| Workspace ledgers (`.vmlab/workspace/<machine>.json`) | They hold host paths and are not part of a freeze (F4) |
| Logs, sockets, built media, `snapshot-state/` | Working data of the first machine |
| `vmlab.wcl`, host config, user names, uids, host paths | The lab file comes from git. The archive stores numeric owners as 0 and no absolute path |

### D5. Identities

An export keeps the guest identities: MACs, hostnames, machine-ids, Windows
SIDs, domain membership, the TPM and the UEFI variables. That is the purpose:
a provisioned lab, for example a domain with joined members, works only with
them. It is the same choice §21.4 makes for worktree labs. The record type
`MachineState` has no credential field, so `state.json` and `base.json` hold no
secret.

The result is that the lab on the first machine and the lab on the second are
copies with the same identities (R2, Q5).

### D6. Secrets

The archive holds guest disks and TPM state, so it holds every secret the lab
holds (F5). The export:

- creates the archive with mode `0600`;
- prints one line that says the archive holds the guests' disks and their
  secrets, and that it must travel like a disk of the lab;
- refuses when a machine's template carries the mark `apple-derived`, with the
  wording of `apple_derived_refusal` (`src/template/store.rs:87`). A delta over
  such a template holds Apple files, and rule C2 lets none leave the machine.

vmlab never pushes a base to a registry in this design (Q3) and does not
encrypt the archive itself (Q4).

### D7. What an import does

In order, and nothing is written before K1 to K7 pass:

1. Read `base.json`, the first entry, and run the checks K1 to K7.
2. Unpack into a staging directory inside `.vmlab/`, with the bounds and the
   path rules the template import uses (`unpack_bounded`,
   `src/template/store.rs:1501`), and check every entry against `digests.json`
   (K8).
3. For each qcow2: refuse an external data file (`refuse_qcow2_data_file`),
   refuse a backing name other than the placeholder, then write the path of the
   local template disk into the header without reading data (`qemu-img rebase
   -u`, `src/template/qimg.rs:433`). K5 has shown that the local template has
   the same bytes, so the unsafe rebase is safe here.
4. Move the staging directory to `.vmlab/freeze/1/`, make the disks read-only,
   write `worktree.json` (generation 1, the snapshot name, and a new field that
   marks the generation as imported) and `worktree-ports.json`.
5. Build each machine of the main lab from the freeze, exactly as a worktree
   lab's `up` does (§21.2): an empty overlay on each frozen disk, the copied
   firmware files, the record with the freeze point as its only snapshot, the
   volumes, and for an `@dev` machine a ledger with `reseed_owed = true`.
   Today `freeze_clone::plan` runs only for a linked worktree. The import runs
   the same plan for the main lab.

After that the second machine is in the state the first machine would be in
right after `vmlab worktree freeze <snapshot>` and `vmlab snapshot restore
<snapshot>`. `up` starts the lab, and linked worktrees clone from it. The
template store's in-use check already walks the chain into the frozen files
(§21.5), so the templates under an imported base are protected with no change.

The import is all or nothing. It is a step list with undos, run by the
rolling-back executor the freeze uses (`src/freeze/steps.rs`).

C9 (#2694) defers K5 for missing bundled templates until after K8 and
the staged disk checks. The store verifies each archive with its normal
size limits and script policy. The import checks the reference and disk
chain against the manifest, installs absent versions, removes the nested
archives from staging and runs K5 again before rebinding. It never
overwrites an existing version. A mismatch refuses the import. Rollback
removes only versions this import added.

C5 (#2690) built the import as `LabRuntime::worktree_import`
(`src/labd/worktree.rs`) over `freeze::base::unpack` (steps 1 to 3 and K8)
and `freeze::base::install` (step 4); step 5 is `freeze_clone::plan` run for
the main lab (`observe_import`) and turned into steps
(`freeze_clone::install_steps`). C6 wires the request. What it decided where
this design is silent:

- C4 (#2689) counts `base.json` and `digests.json` in `unpacked_bytes` and
  lists `base.json` in `digests.json`. The unpack charges the other files
  against `unpacked_bytes` and refuses an archive whose files unpack to
  more. K8 checks a listed `base.json` against the bytes the checks read.
- The unpack takes only the entries D2 names for the manifest's machines and
  volumes, as regular files or directories. A link, a special file, a
  `tsc-hz` (D4), a disk the manifest does not list, or an entry after
  `digests.json` refuses the import as a damaged archive. Everything it
  writes is mode `0600` (`0700` for a directory). Its limits: 1 TiB in all,
  256 GiB for one entry, 64 MiB for a machine file that is not a disk, and
  262,144 entries.
- Step 3 also checks each disk's virtual size against the manifest, that a
  disk other than a VM's primary disk names no backing file, that each
  `state.json` is a reduced record (`is_reduced`), that a container's record
  pins the manifest's image and digest, and that a VM's `clone-source` is
  the manifest's source. Every difference is listed in one refusal.
- Step 5 writes `freeze-generation` beside each machine's disks, as a
  worktree clone has it, and refuses the import when a machine of the
  archive would not be built from the freeze.
- K2 also refuses a named volume that the lab and the archive both hold:
  the clone plan keeps a volume the lab has, which would drop the
  archive's copy without a word.
- K5 asks the image cache offline only. An image it does not hold counts as
  pullable, because `up` pulls a container at the digest its record pins.
- K6 asks `vmlab_refusals` without the hardware a template adds, which
  `up` checks again before any boot.
- The mark in `worktree.json` is `"imported": true`. A later `vmlab worktree
  freeze` keeps it, and `vmlab worktree thaw` removes it with the file.
  C6 (#2691) shows `imported` on generation 1 in the `worktree status` table
  and JSON. Later generations are local even while the family keeps the mark.
- An imported main lab refuses a `connect {}` peer on `up` (Q5, O5b), in
  its own words (`IsolationPlan::refusal`).
- Step 3's rebind found that `vmlab-disk`'s `rebase -u` opened the old
  backing chain, which `qemu-img rebase -u` never does, so it failed on the
  placeholder that names no file. It now opens the image without its chain
  (`Qcow2Image::open_unchained`), with an S2 test against `qemu-img`.

### D8. The checks of an import, and what a mismatch does

| Code | Check | On a mismatch |
|---|---|---|
| K1 | `format` is one this vmlab knows | Refuse. Name the vmlab version that wrote the archive |
| K2 | The lab is in a main checkout, is stopped, has no `worktree.json`, and no machine has a disk | Refuse. Name `vmlab destroy` or `vmlab worktree thaw` |
| K3 | Every machine of the archive is declared in `vmlab.wcl` with the same kind and the same source string. This is the rule of §21.2 (`machine_source`, `src/labd/freeze_clone.rs:350`) | Refuse the whole import. List each machine with the archive's value and the declared value, and name the archive's `commit` (Q2) |
| K4 | Every disk of an archive machine is declared, with the same virtual size | As K3 |
| K5 | For each VM, the store holds each template disk of its backing identity with the same sha256. For each container, the image digest is in the cache or can be pulled | Refuse. List each missing or different template with the command that gets it (`vmlab template pull` or `vmlab template import`). A template built on this machine with other bytes is named as such |
| K6 | This host can run each machine: `vmlab_refusals` for its arch and devices | Refuse, with the list vmlab already prints on `up` |
| K7 | Free space for the archive's unpacked size, from `base.json` | Refuse. Name the size needed |
| K8 | Every unpacked entry has the sha256 and the size of `digests.json` | Refuse. Remove the staging directory. The archive is damaged |

C2 (#2687) built K1 to K7 as `freeze::base::check::check`, a pure function
of the bytes of `base.json` and the facts the daemon gathers: the lab
(`LabFacts`), the declared machines with the refusals of `vmlab_refusals`
already computed for each (`DeclaredMachine`), and the store and the image
cache (`StoreFacts`). An unread manifest is refused by K1 alone. Every other
failing check is listed in one refusal, in the order of the codes, with the
archive's lab and commit said once under a K3 or K4. K2 also refuses a
linked git worktree, which D1 implies and the table does not say. K4 takes a
declared disk whose size the lab file does not fix (the primary disk of a
template clone, whose bytes K5 binds) as matching. K5 calls a store template
"built or imported on this machine" when no pull installed it (its
`pulled_from` is empty). For a container, "can be pulled" is a fact the
caller supplies.

A machine that the lab file declares and the archive does not hold is no
mismatch. It is built from its template on `up`, as §21.2 says for a worktree.

A different vmlab version with the same `format` is no mismatch. The import
prints one line that names both versions. Three existing mechanisms cover the
difference: the record's fields have serde defaults, a stale guest agent is
replaced on `up` (`agent_update`), and an old hypervisor identity moves to
vmlab-hv at the next start (§22.3). `format` goes up when a new vmlab writes a
record or a file that an old vmlab would read wrongly. An old vmlab then
refuses by K1. It never guesses.

### D9. What is reused, and what is new

Reused from the template export and import:

- the `tar` and zstd streaming, and the bounded, path-checked unpack;
- `sha256_file`, the staging directory that the sweeper leaves alone, and the
  qcow2 header check;
- the apple-derived refusal.

Reused from worktree labs: the clone plan, the step executor, the in-use walk,
worktree isolation and the port slots.

New: the manifest and its format gate, the collapse of a chain into one delta
(D3), the checks K1 to K8, the backing rebind, the reduced record, the two
verbs and their protocol requests.

A frozen disk has the same shape as a template variant: an overlay on a
template base, bound by the base's sha256 (ADR-0017). The design uses the same
binding. It does not store a base as a variant in the template store, because a
template is sealed and gives every clone a new identity, and a base must keep
its identities and its TPM.

## Size and time against a rebuild

On 2026-12-17 on Helios, C1 used vmlab 0.49.0-alpha with its matching guest
and hypervisor bundles, QEMU image tools 11.1.3 and zstd 1.5.7. The lab was
`examples/winsrv-desktop` (one VM, four vCPUs, 8 GiB RAM) with the cached
`x86_64/windows-server-2025@26100.1742.9` template. The optional viewer had
no display. The guest reached readiness and the lab shut down normally.

A rebuild from an empty lab directory took **346.424 s** through `up --wait`.
Shutdown took 7.015 s, the offline snapshot 0.156 s and freeze 5.745 s,
or **359.340 s** from the start of the build through generation 1.

`D` counts allocated bytes in the converted disks plus named volumes. Here
there were no volumes. Generation 1 occupied 2,020,773,888 bytes including
metadata and snapshots. The converted disk occupied **1,645,285,376 bytes**
(3,213,448 blocks of 512 bytes), with a file length of 1,645,346,816 bytes.
The level 3 archive was about 83% of `D`.

| zstd level | Workers | Archive bytes | Stage (s) | tar + zstd (s) | Total write (s) |
|---|---|---|---|---|---|
| 1 | 1 | 1,378,872,996 | 10.880 | 0.800 | 11.680 |
| 1 | 4 | 1,378,872,994 | 19.989 | 0.392 | 20.381 |
| 3 | 1 | 1,366,396,708 | 20.544 | 1.453 | 21.996 |
| 3 | 4 | 1,366,396,709 | 18.054 | 0.605 | 18.659 |
| 6 | 1 | 1,361,099,552 | 15.245 | 2.530 | 17.774 |
| 6 | 4 | 1,361,099,555 | 17.971 | 1.018 | 18.989 |

Each row is one wall-clock run on the same freeze after a verification pass.
Staging includes copying the machine files, conversion and the placeholder
rebase. Four workers cut compression time at every level. Staging varied
enough to obscure that gain in total time. The manual archive includes the
machine files and delta. It excludes the proposed manifest, digest creation,
transfer and import. No second host or end-to-end restore was timed.

### C1 commands

Run in a private directory with the release binaries on `PATH`, matching
`VMLAB_GUEST_ASSET_DIR`, private XDG runtime, state, config and cache
directories, and the existing template store. Set `example` to the absolute
path of `examples/winsrv-desktop/vmlab.wcl`. The only snapshot was `base`
and the record had no timed-out run. The single disk backed directly onto
the template. For a longer chain the immediate backing file would be wrong.

```bash
set -eu -o pipefail
umask 077
export VMLAB_SKIP_UPDATES=1
mkdir lab
install -m600 "$example" lab/
git init -q lab
(
  cd lab
  trap 'vmlab down --force || true; vmlab daemon stop' EXIT
  time timeout 400 vmlab up --wait
  time vmlab down
  time vmlab snapshot create base
  time vmlab worktree freeze base
  vmlab daemon stop
  trap - EXIT
)
f=lab/.vmlab/freeze/1
du -sB1 "$f"
src=$(find "$f" -name disk0.qcow2)
m=$(basename "$(dirname "$src")")
backing=$(qemu-img info --output=json "$src" | jq -er '."full-backing-filename"')
for level in 1 3 6; do
  for threads in 1 4; do
    dir=$PWD/run-$level-$threads
    mkdir "$dir"
    dst=$dir/$m/disk0.qcow2
    time {
      time {
        tar -C "$f" --exclude=disk0.qcow2 --exclude=tsc-hz -cf - "$m" |
          tar -C "$dir" -xf -
        qemu-img convert -f qcow2 -O qcow2 -B "$backing" -F qcow2 "$src" "$dst"
        qemu-img rebase -u -f qcow2 -F qcow2 -b template.qcow2 "$dst"
      }
      time tar --owner=0 --group=0 --numeric-owner -C "$dir" -cf - "$m" |
        zstd -q -"$level" -T"$threads" -o "$dir/base.tar.zst"
    }
    stat -c '%s %b' "$dst"
    stat -c '%s %a' "$dir/base.tar.zst"
    zstd -tq "$dir/base.tar.zst"
    test -n "$dir" && test "$dir" != / && rm -r -- "$dir"
  done
done
```

In the verification pass, before rebasing, `qemu-img compare -q "$src" "$dst"`
passed and `qemu-img info --output=json "$dst"` showed no internal snapshots.
After rebasing, `cmp` matched each timed delta to that reference. All six
archives had mode 0600 and passed `zstd -tq`. The temporary lab, reference
and archives were removed after use.

Three limits on these numbers:

- The template is not in them. The second machine still needs each template
  with the same bytes (F2). When it pulls them from a registry, that time is
  the same as for a rebuild. When the templates were built on the first
  machine, they must travel too (Q1), and each adds its own size.
- The template archive limit is 256 GiB in total and 128 GiB for one entry
  (`src/template/store.rs:1469`). A base can be larger than a template. C5
  (#2690) set the limits of a base archive to 1 TiB in total and 256 GiB for
  one entry (D7), with the manifest's `unpacked_bytes` as the tighter bound
  of each archive.
- An export needs about `D` of temporary space (D3), and an import needs the
  archive and `D` at the same time.

## Risks

- R1: A template that both machines built from the same recipe has different
  bytes. Then K5 refuses, and the user must move the template first. This is
  the most likely first failure. The refusal must say exactly this (K5).
- R2: Two machines now run labs with the same MACs, SIDs and domain identity.
  They share no vmlab network, but both can reach the same outside service, and
  a `connect {}` peer could put them on one wire (Q5).
- R3: The second host has another CPU. A guest boots cold from an offline
  snapshot, so this is the same as moving a disk to another computer. A guest
  that binds a licence or a sealed key to the CPU can complain. vmlab cannot
  check that.
- R4: The collapse of D3 depends on the image tool writing exactly the clusters
  above the template. C3 proves it with a byte comparison of the guest-visible
  content before any archive is trusted.
- R5: An archive is a file from another machine. The import treats it as
  hostile input: bounded unpack, no external data file, no backing name but the
  placeholder, digests checked before the install. A fuzz target for
  `base.json` belongs in `docs/reviews/fuzz-coverage.md` (C2).

## Cards

| Code | Size | Card | Depends on |
|---|---|---|---|
| C1 | S | Measure on helios: freeze a real lab, write its newest generation by hand as D3 says, and record `D`, the archive size, and the times for zstd levels and thread counts. Replace the estimates of this document with the numbers | none |
| C2 | M | Built by #2687. The manifest: `base.json` and `digests.json` as types with the format gate, the reduced record, and the checks K1 to K7 as one pure function over the manifest, the declared machines and the store facts (ADR-0003), with tests and a fuzz target | none |
| C3 | M | The disk half of an export: collapse one frozen chain into one delta over its template with no internal snapshot and the placeholder backing name, in both image tools, with a test that compares guest-visible content | none |
| C4 | M | #2689. `worktree.export` in the lab daemon: the plan and the archive writer over C2 and C3, the refusals (not frozen, linked worktree, apple-derived), mode `0600` and the warning line | C2, C3 |
| C5 | L | Built by #2690. `worktree.import` in the lab daemon: the bounded unpack, K8, the header checks and the rebind, the install as generation 1, and the main lab built from the freeze, as one step list with undos | C2 |
| C6 | S | The CLI verbs `vmlab worktree export` and `import`, the protocol vocabulary, `docs/protocol.md`, and `worktree status` naming an imported generation | C4, C5 |
| C7 | S | #2692 documents Q1–Q6 in PRD §21.8, the ADR-0019 amendment and the worktree guide and command reference. Template bundling follows in C9. | C6 |
| C8 | M | #2693. The `worktree_base` e2e scenario exports a frozen VM, checks K5 in an empty second store, transfers the template, imports the base and boots the main lab and a linked clone from generation 1 (D7) | C6 |
| C9 | M | Optional, only with O1b of Q1: `export --with-templates` puts each template's archive into the base archive, and the import installs them first through the store | C6 |

## Questions for the operator

- Q1: How does the second machine get the templates under the base?
  - O1a: The archive holds deltas only. The import refuses until the store
    holds the same template bytes (K5).
  - O1b: As O1a, and a flag `--with-templates` adds the templates to the
    archive (C9).
  - O1c: The export always flattens each disk into a whole disk with no
    template under it. The archive grows by one template per machine, and the
    template store no longer knows the base.
  - Recommendation: O1a now, O1b as the next card. O1a is the smallest archive
    and reuses the binding of ADR-0017. O1b removes R1 for labs that build
    their own templates. O1c repeats the template in every machine's disk.
  - Answered 2026-12-17 by the operator: O1a now, and O1b as the next card (C9, #2694).
- Q2: What does an import do when one machine of the archive does not match the
  lab file (K3, K4)?
  - O2a: Refuse the whole import and list every difference.
  - O2b: Import the machines that match, and build the others from their
    templates, as §21.2 does for a worktree.
  - Recommendation: O2a. A second machine normally has the same commit, so a
    difference is a mistake to show. O2b can give a lab in which half the
    machines are provisioned and half are new, which a domain does not survive.
  - Answered 2026-12-17 by the operator: O2a.
- Q3: Is a file the only transport?
  - O3a: A file only. The user moves it.
  - O3b: Also `push` and `pull` of a base through an OCI registry.
  - Recommendation: O3a. A base holds the lab's secrets (F5), and a registry
    makes it easy to publish them by mistake.
  - Answered 2026-12-17 by the operator: O3a.
- Q4: Does vmlab encrypt the archive?
  - O4a: No. Mode `0600`, a warning line, and the user encrypts it in transit.
  - O4b: Yes, with a passphrase.
  - Recommendation: O4a. The lab's disks are not encrypted at rest either, and
    a second key format is more to maintain.
  - Answered 2026-12-17 by the operator: O4a.
- Q5: Two machines hold the same guest identities after an import (R2). What
  does vmlab do about it?
  - O5a: Nothing more than §21.4 does today, and the manual says it.
  - O5b: A lab with an imported base refuses a `connect {}` peer, as a worktree
    lab does.
  - Recommendation: O5b. The mark in `worktree.json` (D7) makes it one check,
    and it closes the only vmlab path that joins the two copies.
  - Answered 2026-12-17 by the operator: O5b.
- Q6: Which state does an export write?
  - O6a: The freeze point of the newest generation only.
  - O6b: Also the main lab's current state, which is in its overlays.
  - Recommendation: O6a. The freeze point is what every worktree lab starts
    from, and it is offline by construction. A user who wants the current state
    takes an offline snapshot and freezes again.
  - Answered 2026-12-17 by the operator: O6a.
