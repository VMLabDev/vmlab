# Architecture Decision Records

Decisions that shape vmlab's module structure. Read the ones that touch the area
you're working in before you start.

`docs/vmlab-prd.md` outranks every ADR here. `CONTEXT.md` is the glossary these
records speak in; where an ADR introduces a term, the glossary carries it too.

| # | Decision | Status |
| --- | --- | --- |
| [0001](0001-hypervisor-seam-substitutes-the-host.md) | The Hypervisor seam substitutes the host, and Machine is the test surface | Accepted, amended 2026-10-30 |
| [0002](0002-machine-is-the-only-route-to-a-machine.md) | The Machine interface is the only route to a machine | Accepted |
| [0003](0003-decisions-are-values-computed-before-execution.md) | Decisions are computed as values before execution | Accepted |
| [0004](0004-lab-status-is-a-typed-projection.md) | Lab status is a typed projection, not an untyped map | Accepted |
| [0005](0005-the-schema-is-reflected-not-restated.md) | The schema is reflected, not restated | Accepted |
| [0006](0006-one-wcl-block-extractor.md) | One WCL block extractor | Accepted |
| [0007](0007-the-wire-protocol-carries-a-typed-vocabulary.md) | The wire protocol carries a typed vocabulary and error codes | Accepted |
| [0008](0008-hardware-resolution-happens-once.md) | Hardware resolution happens once, for both machine kinds | Accepted |
| [0009](0009-build-hardware-resolves-block-over-source-template.md) | Build hardware resolves block over source template, and the profile stays live | Accepted |
| [0010](0010-the-supervisor-owns-the-template-store.md) | The supervisor owns the template store, and every surface asks it | Accepted |
| [0011](0011-a-lab-name-is-its-host-global-runtime-identity.md) | A lab name is its host-global runtime identity | Accepted, amended 2026-10-25 and 2026-10-28 |
| [0012](0012-vmlab-terminates-ssh-on-the-host.md) | vmlab terminates SSH on the host | Superseded |
| [0013](0013-the-host-opens-channels-the-guest-answers.md) | The host opens channels, the guest answers | Accepted |
| [0014](0014-the-workspace-is-a-guest-local-copy-of-a-canonical-host-tree.md) | The workspace is a guest-local copy of a canonical host tree | Accepted |
| [0015](0015-one-guest-side-spawner-seam-carries-identity.md) | One guest-side Spawner seam, and identity is its parameter | Accepted |
| [0016](0016-a-shared-app-rides-the-guest-familys-own-window-protocol.md) | A shared app rides the guest family's own window protocol | Accepted, amended 2026-12-01 |
| [0017](0017-a-template-version-is-a-base-plus-sealed-variants.md) | A template version is a base plus sealed variants, stored as overlays | Accepted |
| [0018](0018-the-supervisor-holds-a-host-gpu-awake.md) | The supervisor holds a host GPU awake between labs | Accepted |
| [0019](0019-a-worktree-lab-is-a-linked-clone-of-a-frozen-main-lab.md) | A worktree lab is a linked clone of a frozen main lab | Accepted |
| [0020](0020-a-hypervisor-reports-capabilities-and-composes-its-own-launch.md) | A hypervisor reports capabilities and composes its own launch | Accepted |
| [0021](0021-a-machine-chooses-its-hypervisor.md) | A machine chooses its hypervisor, and vmlab-hv is the second | Accepted |
| [0022](0022-import-the-hypervisor-into-the-vmlab-workspace.md) | Import the hypervisor into the vmlab workspace | Accepted |
| [0023](0023-a-client-reaches-its-account-through-one-port-service.md) | A client reaches its account through one port service | Accepted, not built |
| [0024](0024-one-install-and-one-template-store-for-the-machine.md) | One install and one template store for the machine, one daemon for each user | Accepted, partly built |

## Format

Each record carries status, date, related records, the context that forced the
decision, the decision itself, and its consequences — what was gained, what was
given up, and what to watch for. A decision that gives nothing up is usually a
decision that has not been made yet.

## Adding one

Number sequentially. Supersede rather than edit: if a decision changes, write a
new record and mark the old one superseded, so the reasoning that led to the
change stays readable.
