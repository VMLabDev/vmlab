# Review findings on main

At `f82489f8b674c15f2d44f55add294bcd37f5f634` on 2026-12-14, 396 items remain open in 239 [proposed assignments](#open-work). 482 are fixed and 58 are classified as not a fault. The four probe tables repeat 45 parent rows and do not increase these totals.

Codes are local to the linked review. Lowercase suffixes separate six residual cases from the original fixes. The fuzz inventory uses P for parsers, T for targets and R for runs. Only its proposed coverage work (N), findings (D) and observations (O) are triaged.

Fixed rows cite the implementation card or commit. Open rows point to the relevant source on this revision and a work ID. Open includes unverified behavior and policy questions that still need a decision. A line identifies where to check the claim, without implying a live reproduction. The not a fault rows describe accepted behavior, unsupported premises or observations with no defect found.

This is a source and history review. For the Windows kernel driver, the repository contains a pin and patches. Locations in upstream files refer to the patched sources described in [the driver review](win3d-driver.md). Cases needing that external tree remain verification work.

## [appshare-media.md](appshare-media.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F1 | A guest writes into the shared media cache through its floppy | fixed | #731 (`a98e6edf`) |
| F2 | The guest decides that the session falls back from waypipe to X11 | fixed | #739 (`41652ddf`) |
| F3 | An RDP session shares the host clipboard with the guest, both ways, with no way to turn it off | fixed | #738 (`78b9d8fe`) |
| F4 | A changed media folder is not used while the lab daemon runs | fixed | #852 (`13c4d70c`) |
| F5 | A change of a file's mode does not rebuild an ISO that records modes | fixed | #852 (`13c4d70c`) |
| F6 | One media folder that cannot be built stops the whole lab from loading | fixed | #853 (`395f21aa`) |
| F7 | An edit during a build is stored under the digest of the old content | fixed | #853 (`395f21aa`) |
| F8 | The detached helper carries the password on its command line | fixed | #733 (`d1853016`) |
| F9 | The X11 proxy sends the host's real cookie to whoever holds the abstract socket name | fixed | #732 (`b60bcc9d`) |
| F10 | The host cookie is not found for two common Xauthority shapes | fixed | #854 (`d370872c`) |
| F11 | An RDP request is refused only after the guest was changed | fixed | #854 (`d370872c`) |
| F12 | The guest can write the two records that only the daemon may write | fixed | #739 (`41652ddf`) |
| F13 | Guest text reaches the terminal with its control characters | fixed | #854 (`d370872c`) |
| N1 | X11 client access is accepted by the sharing policy | not a fault | `ADR-0016` |
| N2 | Waypipe still parses guest traffic as desktop user | open | `src/appshare/waypipe.rs:26` · W001 |
| N3 | Pending connections spawn independent tasks without a session quota | open | `src/appshare/mod.rs:643` · W002 |
| N4 | X11 setup has no individual deadline | open | `src/appshare/x11.rs:340` · W002 |
| N5 | Detached helper loses later diagnostics | open | `src/cli/app.rs:253` · W003 |
| N6 | Failed FreeRDP sessions left log directories behind | fixed | `7983cded4` |
| N7 | Bad host configuration silently selected PATH binaries | fixed | #976 |
| N8 | Socket mode is tightened after bind | open | `src/labd/app_share.rs:448` · W004 |
| N9 | Cache collection has no routine caller | open | `src/media/cache.rs:127` · W005 |
| N10 | Concurrent builders shared a temporary name | fixed | `de397cc74` |
| N11 | Directory traversal follows link cycles | open | `src/media/hash.rs:92` · W006 |
| N12 | Lossy names can select the wrong input | open | `src/media/hash.rs:84` · W006 |
| N13 | Floppy capacity omits directory entries | open | `src/media/floppy.rs:82` · W007 |
| N14 | Media label errors surface only at build | open | `src/media/iso.rs:74` · W007 |
| N15 | Verify long Joliet names survive image creation | open | `src/media/iso.rs:46` · W007 |
| N16 | Cached answer images inherit the umask | open | `src/media/cache.rs:86` · W005 |
| N17 | Legacy host/unix display syntax selects TCP | open | `src/appshare/x11.rs:60` · W003 |

## [config.md](config.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F1 | A pulled template's `display` becomes a QEMU `-device` | fixed | #540 (`8ced444b`) |
| F2 | The trust list is a text prefix on an unnormalised repository | fixed | #548 (`6f6e4491`) |
| F3 | The Apple SMC OSK is in QEMU's argv | fixed | #544 (`c4432ccb`) |
| F4 | Two `disk` blocks with one name share one image | fixed | #558 (`6246d468`) |
| F5 | A validation error prints passwords and secret values | fixed | #545 (`b59bdc92`), #975 |
| F6 | `HostConfig`'s `Debug` output holds the PSK | fixed | #545 (`b59bdc92`) |
| F7 | `host.subnet_pool` is never read | fixed | #870 (`3d188255`) |
| F8 | Any subnet prefix is accepted, and `gateway_ip` overflows | fixed | #564 (`3aef3801`) |
| F9 | Paths in QEMU option values are not comma-escaped | fixed | #569 (`40979ddf`) |
| F10 | Names that differ only in case share one DNS name | fixed | #577 (`797c8a37`) |
| F11 | A malformed `dns_upstream` falls back without a word | fixed | #578 (`a534ada9`), #978 |
| F12 | An explicit share `name` is unchecked | fixed | #570 (`04387024`) |
| F13 | `@dev` arguments are not validated | fixed | #570 (`04387024`), #977 |
| F14 | Port 0 and an ICMP rule with a port pass validation | fixed | #578 (`a534ada9`) |
| F15 | `oci_chunk_size` is bounded only when a push starts | fixed | #870 (`3d188255`), #978 |
| F16 | The digest blanks span-like text inside declared strings | fixed | #870 (`3d188255`) |
| N1 | Schema import detection uses substring matching | open | `src/config/mod.rs:89`, `src/config/host.rs:266` · W008 |
| N2 | Disk imports have no loader root restriction | open | `src/config/mod.rs:98` · W008 |
| N3 | Arbitrary QEMU arguments could confuse OSK redaction | fixed | `c014ff80d` |
| N4 | SMC key exposure in the machine description avoided by pipe | fixed | `e2c40595c` |
| N5 | Weak PSKs pass configuration checks | open | `src/supervisor/trunk_auth.rs:43` · W009 |
| N6 | Login passwords persist in template metadata | open | `src/template/meta.rs:576` · W010 |
| N7 | Imported logins bypass label and default checks | open | `src/template/meta.rs:740` · W010 |
| N8 | Pulled resource sizes lack ceilings even after QEMU removal | open | `src/qemu/resolve.rs:752` · W011 |
| N9 | Lab sinkhole misses the segment pattern check | open | `src/config/validate.rs:184` · W012 |
| N10 | Network records and gateways lack semantic checks | open | `src/config/validate.rs:111` · W012 |
| N11 | Forward target membership on segment goes unchecked | open | `src/config/validate.rs:176` · W012 |
| N12 | Reserved NAT name fails only during network build | open | `src/labd/network.rs:267` · W012 |
| N13 | Firmware size resolver failures disappear during validation | open | `src/config/validate.rs:2544` · W011 |
| N14 | Template extraction allows zero CPUs | open | `src/config/extract.rs:1028` · W011 |
| N15 | Login user spelling is unchecked | open | `src/config/validate.rs:1539` · W010 |
| N16 | GPU address is read as an ordinary string | open | `src/config/host.rs:405` · W013 |
| N17 | Host changes can mix fresh and cached settings | open | `src/oci/client.rs:756` · W014 |
| N18 | Profile loading fails explicitly on a bad file | not a fault | `src/profiles/mod.rs:219` |
| N19 | Removal joins store components without validating each | open | `src/template/store.rs:762` · W015 |
| N20 | Literal redaction cannot cover arbitrary guest transformations | not a fault | `src/labd/playbook_vars.rs:213` |

## [config-2.md](config-2.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F17 | An unreadable host config becomes the defaults | fixed | #976 (`6a173b30`) |
| F18 | An issue in an imported file is placed in the top file | fixed | #976 (`6a173b30`) |
| F19 | A `~` share is checked under the lab root | fixed | #977 (`6c919b59`) |
| F20 | A guest root spelled with dots passes | fixed | #977 (`6c919b59`) |
| F21 | `workspace_max_file = 0` loads | fixed | #978 (`1b92f696`) |
| F22 | Any `subnet_pool` loads | fixed | #978 (`1b92f696`) |
| F23 | A MAC that no NIC can hold passes | fixed | #979 (`cc13d3f8`) |
| F24 | A share's `guest` path is not checked | fixed | #977 (`6c919b59`) |
| F25 | A registry reference the pull refuses passes validation | fixed | #979 (`cc13d3f8`) |
| F26 | `dns_upstream` port 0 and any `dns_suffix` load | fixed | #978 (`1b92f696`) |
| F27 | A secret under a mistyped field name is printed | fixed | #975 (`df634e56`) |
| F28 | Two instance ids give one effective name | fixed | #979 (`cc13d3f8`) |
| F29 | TCP and UDP forwards on one host port are duplicates | fixed | #979 (`cc13d3f8`) |
| N21 | Only the first host block is read | open | `src/config/host.rs:284` · W016 |
| N22 | Volume targets and environment names can repeat | open | `src/config/validate.rs:556` · W017 |
| N23 | Subnet host bits and DNS server placement go unchecked | open | `src/config/validate.rs:114` · W012 |
| N24 | Resolver errors for zero VM memory are dropped | open | `src/config/validate.rs:2544` · W011 |
| N25 | Login family depends on profile spelling | open | `src/config/validate.rs:1524` · W018 |
| N26 | macOS hardware and login tests disagree on custom names | open | `src/config/hypervisor.rs:885` · W018 |
| N27 | Nonregular config paths silently select defaults | open | `src/config/host.rs:240` · W016 |
| N28 | Malformed trust entries load silently | open | `src/config/host.rs:347` · W016 |
| N29 | Store reference components are unchecked | open | `src/config/model.rs:1657` · W015 |
| N30 | Rejected source URLs appear in diagnostics | open | `src/config/extract.rs:1181` · W019 |
| N31 | Duplicate architecture refusal wording was cosmetic | not a fault | `docs/reviews/config-2.md:400` |

## [config-2-probes.md](config-2-probes.md)

The probes reproduce cases from [config-2.md](config-2.md). Rows use the parent finding codes and current dispositions.

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F18 | An issue in an imported file is placed in the top file | fixed | p8, p8b, p8c · #976 (`6a173b30`) |
| F19 | A `~` share is checked under the lab root | fixed | p1 · #977 (`6c919b59`) |
| F20 | A guest root spelled with dots passes | fixed | p2 · #977 (`6c919b59`) |
| F21 | `workspace_max_file = 0` loads | fixed | p6 · #978 (`1b92f696`) |
| F22 | Any `subnet_pool` loads | fixed | p6 · #978 (`1b92f696`) |
| F23 | A MAC that no NIC can hold passes | fixed | p4 · #979 (`cc13d3f8`) |
| F24 | A share's `guest` path is not checked | fixed | p3 · #977 (`6c919b59`) |
| F25 | A registry reference the pull refuses passes validation | fixed | p5 · #979 (`cc13d3f8`) |
| F26 | `dns_upstream` port 0 and any `dns_suffix` load | fixed | p6 · #978 (`1b92f696`) |
| F27 | A secret under a mistyped field name is printed | fixed | p7b · #975 (`df634e56`) |
| F28 | Two instance ids give one effective name | fixed | p10 · #979 (`cc13d3f8`) |
| F29 | TCP and UDP forwards on one host port are duplicates | fixed | p11 · #979 (`cc13d3f8`) |
| N21 | Only the first host block is read | open | p7 · `src/config/host.rs:284` · W016 |
| N22 | Volume targets and environment names can repeat | open | p11 · `src/config/validate.rs:556` · W017 |
| N23 | Subnet host bits and DNS server placement go unchecked | open | p11 · `src/config/validate.rs:114` · W012 |
| N24 | Resolver errors for zero VM memory are dropped | open | p11 · `src/config/validate.rs:2544` · W011 |
| N28 | Malformed trust entries load silently | open | p6 · `src/config/host.rs:347` · W016 |

## [containers.md](containers.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F1 | A forward and the NAT MAC binding follow the address the guest claims | fixed | #614 (`aa2f580b`), #1617, #1627 |
| F2 | A ctl write has no timeout, so a silent micro-VM hangs its stop | fixed | #642 (`c0eb1652`) |
| F3 | Changing `image =` keeps the old writable layer over the new image | fixed | #777 (`1934f22f`) |
| F4 | The console log grows without bound, and `logs` reads all of it | fixed | #643 (`2aa410e5`) |
| F5 | A start that fails on its second virtiofsd leaves the first one running | fixed | #829 (`46984f5d`) |
| F6 | A real-time `StopSignal` powers the micro-VM off before the workload starts | fixed | #830 (`6f020163`) |
| F7 | A FIFO at `/.vmlab/busybox` hangs PID 1 at boot | fixed | #831 (`1d193418`) |
| F8 | A `workdir` the image lacks fails the launch | fixed | #832 (`cb0eb481`) |
| N1 | The micro-VM is the isolation boundary for root workloads | not a fault | `guest/cinit/src/container.rs:258` |
| N2 | CIFS fallback shared the lab credential | fixed | #609 |
| N3 | Healthcheck descendants can leave the kill group | open | `guest/cinit/src/health.rs:102` · W020 |
| N4 | Start failure publishes stopped before teardown | fixed | `46984f5d3` |
| N5 | Root-prefixed shell and home probes can follow absolute links outside rootfs | open | `guest/agent/src/unix/container.rs:162` · W021 |
| N6 | Idle exec uses the micro-VM PID namespace by design | not a fault | `guest/agent/src/unix/container.rs:23` |
| N7 | Bursts can evict unclaimed healthcheck exits | open | `guest/cinit/src/reap.rs:21` · W020 |
| N8 | Partial scratch disks survive failed creation | open | `src/labd/container.rs:876` · W022 |

## [containers-2.md](containers-2.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| G1 | The ctl watcher never ends: one task, one socket and the instance leak per run | fixed | #1102 (`cde244a0`) |
| G2 | The DHCP lease is never renewed, so the container loses its DNS name | fixed | #1103 (`28ab7e21`) |
| G3 | A long container name makes the virtiofs tag longer than 36 bytes | fixed | #1104 (`c8d60f78`) |
| G4 | The micro-VM's DHCP hook ignores option 121 | fixed | #1103 (`28ab7e21`) |
| G5 | An index digest in `image =` needs the registry at every daemon start | fixed | #1105 (`9869ad11`) |
| G6 | The health verdict of a run survives its stop | fixed | #1105 (`9869ad11`) |
| G7 | No healthcheck runs during the start period | fixed | #1105 (`9869ad11`) |
| G8 | A relative `workdir` is taken | fixed | #1104 (`c8d60f78`) |
| G9 | The QEMU argv of a container does not double a comma in a path | fixed | #1104 (`c8d60f78`) |
| G10 | `has_healthcheck` reads the lab file only | fixed | #1105 (`9869ad11`) |
| M1 | Process exit can race delivery of the exit code | open | `src/labd/container.rs:1084` · W023 |
| M2 | Old readiness loops can observe a new run | fixed | `9869ad110` |
| M3 | Online restore leaves health stale until replay | open | `src/labd/container.rs:1268` · W024 |
| M4 | Scratch digest writes are non-atomic | open | `src/labd/container.rs:879` · W022 |
| M5 | Supplementary groups omit image memberships | open | `guest/cinit/src/container.rs:167` · W025 |
| M6 | Malformed passwd records without seven fields are skipped | not a fault | `guest/cinit/src/users.rs:31` |
| M7 | Equal route metrics on multiple NICs | fixed | #1103 |
| M8 | Resolver output omits DHCP search domain | open | `guest/cinit/src/net.rs:88` · W026 |
| M9 | Idle stop gives exec children no grace period | open | `guest/cinit/src/main.rs:183` · W027 |
| M10 | Volumes require networking even for local transports | open | `src/config/validate.rs:522` · W028 |
| M11 | Early stop is queued through mount and DHCP setup | open | `guest/cinit/src/ctl.rs:181` · W027 |

## [dev-machines.md](dev-machines.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F1 | A workspace may hold the lab's state directory | fixed | #690 (`136bf6cd`) |
| F2 | A restore while the host workspace directory is away skips the bracket | fixed | #693 (`7b8537a7`) |
| F2c | A changed, missing host path can inherit the old recorded root | open | `src/labd/lab.rs:4180` · W237 |
| F2b | Worktree clone can omit the re-seed marker when the directory is absent | open | `src/labd/lab.rs:1746` · W237 |
| F2a | Capture still consults workspace_of when the host directory is absent | open | `src/labd/lab.rs:4486`, `src/labd/workspace/syncer.rs:632` · W237 |
| F3 | A running dev machine with no syncer is treated as stopped | fixed | #694 (`294c5dc1`) |
| F4 | A stop takes no last pass and records nothing about owed work | fixed | #695 (`ecb8873d`) |
| F5 | `destroy` does not ask about a halted or unsynced workspace | fixed | #695 (`ecb8873d`) |
| F5a | Destroy still passes the directory-dependent lookup to the ledger guard | open | `src/labd/lab.rs:3919`, `src/labd/workspace/syncer.rs:717` · W237 |
| F6 | One machine's pass holds a host-wide lock across its guest I/O | fixed | #858 (`fa5667d2`) |
| F7 | `dev sync diff` reads a guest file of any size into memory | fixed | #696 (`224495e5`) |
| F8 | Guest names and guest text reach the terminal with their escapes | fixed | #859 (`f2e64b51`) |
| F9 | `dev sync diff` calls a symlink and a file identical | fixed | #859 (`f2e64b51`) |
| F10 | The refusal for a stopped machine names verbs that cannot answer | fixed | #859 (`f2e64b51`) |
| N1 | Resolve-all can include unseen paths beyond status cap | open | `src/labd/lab.rs:4214` · W029 |
| N2 | Resolution accepts paths outside the halt | open | `src/labd/workspace/plan.rs:843` · W029 |
| N3 | Guest edits can land between flush and suspension | open | `src/labd/lab.rs:4689`, `src/labd/lab.rs:4675` · W030 |
| N4 | Reload can miss a suspended syncer | open | `src/labd/lab/reload.rs:294` · W030 |
| N5 | Pull can grant all host users write access | open | `src/labd/workspace/guest.rs:161` · W031 |
| N6 | Destroy ignores ledger removal failure | open | `src/labd/lab.rs:1909` · W032 |
| N7 | Changing roots discards halt and re-seed state | open | `src/labd/workspace/ledger.rs:372` · W032 |
| N8 | Marker overstates status completeness | open | `src/labd/workspace/halt.rs:200` · W029 |
| N9 | Diff can block on a named FIFO | open | `src/labd/workspace/diff.rs:211` · W033 |
| N10 | Absolute or parent paths can select a workspace outside the lab | open | `src/config/validate.rs:2578` · W034 |
| N11 | CLI uses only the selected name from shipped profiles | not a fault | `src/cli/dev.rs:497` |

## [dev-machines-probes.md](dev-machines-probes.md)

The probes reproduce cases from [dev-machines.md](dev-machines.md). Rows use the parent finding codes and current dispositions.

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F1 | A workspace may hold the lab's state directory | fixed | p2 · #690 (`136bf6cd`) |
| F2 | A restore while the host workspace directory is away skips the bracket | fixed | p8 · #693 (`7b8537a7`) |
| F3 | A running dev machine with no syncer is treated as stopped | fixed | p9 · #694 (`294c5dc1`) |
| F4 | A stop takes no last pass and records nothing about owed work | fixed | p3 · #695 (`ecb8873d`) |
| F5 | `destroy` does not ask about a halted or unsynced workspace | fixed | p10 · #695 (`ecb8873d`) |
| F6 | One machine's pass holds a host-wide lock across its guest I/O | fixed | p1 · #858 (`fa5667d2`) |
| F7 | `dev sync diff` reads a guest file of any size into memory | fixed | p4 · #696 (`224495e5`) |
| F8 | Guest names and guest text reach the terminal with their escapes | fixed | p6, p7 · #859 (`f2e64b51`) |
| F9 | `dev sync diff` calls a symlink and a file identical | fixed | p5 · #859 (`f2e64b51`) |

## [display.md](display.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F1 | hvdisplay: a surface configure is used without a size limit, and two messages abort the lab daemon | fixed | #613 (`420059f0`) |
| F2 | vnc: rectangle, cursor and text sizes from the server are allocated before any check | fixed | #637 (`54d8c671`) |
| F3 | Display server: one failed accept ends both display sockets for the life of the VM, and nothing limits connections or the time of a handshake | fixed | #638 (`818b0072`) |
| F4 | Display server: a dma-buf client that does not send Release stops the guest's GPU commands and a machine reset | fixed | #639 (`cf32e91b`) |
| F5 | Display server: CpuCopy is accepted from a client that never got a surface, and each one forces a capture and a full frame for every client | fixed | #788 (`d3aed1b1`) |
| F6 | Input: one pointer report that the guest never takes blocks every later key | fixed | #789 (`d97b310f`) |
| F7 | The display sockets get no mode and no peer check from vmlab-hv | fixed | #613 (`420059f0`) |
| N1 | Focus starts clipboard sharing without a separate prompt | open | `hv/crates/vmlab-hv-viewer/src/clipboard.rs:121` · W035 |
| N2 | Same-pass clipboard readback can race guest updates | open | `hv/crates/vmlab-hv-viewer/src/clipboard.rs:175` · W035 |
| N3 | Non-I/O render errors end the viewer | open | `hv/crates/vmlab-hv-viewer/src/shell.rs:42` · W036 |
| N4 | Client without resize negotiation must reconnect | not a fault | `hv/crates/vmlab-hv-display/src/rfb.rs:249` |
| N5 | CPU client registration precedes handshake | open | `hv/crates/vmlab-hv-display/src/rfb.rs:82` · W037 |
| N6 | Pointer moves also invalidate cursor shape | open | `hv/crates/vmlab-hv-display/src/core.rs:690` · W038 |
| N7 | Readback retries immediately on WouldBlock | open | `hv/crates/vmlab-hv-display/src/core.rs:1266` · W038 |
| N8 | VNC connection lacks handshake deadline | open | `src/vnc.rs:107` · W039 |
| N9 | Native stream limits each read separately | open | `src/hvdisplay.rs:361` · W039 |
| N10 | Native pixels come from peer-selected file descriptors | open | `src/hvdisplay.rs:191` · W039 |
| N11 | Reconnect may replay a partially sent input batch | open | `src/hvdisplay.rs:310` · W040 |
| N12 | Input channel leaves LED notifications unread | open | `src/hvdisplay.rs:280` · W040 |
| N13 | Large rectangle offsets use 32-bit arithmetic | open | `src/record/core.rs:386` · W041 |
| N14 | Unknown keysyms disappear silently | open | `hv/crates/vmlab-hv-display/src/rfb.rs:347` · W042 |
| N15 | Event delivery lacks backpressure | open | `hv/crates/vmlab-hv-viewer/src/shell.rs:481` · W036 |

## [display-2.md](display-2.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F8 | hvdisplay: the damage of one frame is read with no limit | fixed | #1071 (`c39851ce`) |
| F9 | The console TCP bridge opens the console to every local user | fixed | #1070 (`07c15f12`) |
| F10 | Keys and buttons stay down after a display client disconnects | fixed | #1072 (`98350f65`) |
| F11 | hvdisplay: the handshake has no timeout and holds the input lock | fixed | #1071 (`c39851ce`) |
| F12 | The console TCP bridge does not pass a close | fixed | #1070 (`07c15f12`) |
| F13 | The viewer replaces a non-text host clipboard at focus | fixed | #1073 (`de0f189c`) |
| F14 | A VGA mode of height 0 makes every publish fail | fixed | #1072 (`98350f65`) |
| F15 | `gui = true` on a template build opens no viewer, and says the wrong thing | fixed | #1073 (`de0f189c`) |
| N16 | First-pass N8–10 and N12 persist for stream and input peers | open | `src/vnc.rs:107`, `src/hvdisplay.rs:191`, `src/hvdisplay.rs:280`, `src/hvdisplay.rs:361` · W039 |
| N17 | Leased CPU copy increments sequence separately | open | `hv/crates/vmlab-hv-display/src/core.rs:962` · W043 |
| N18 | Pointer input captures full screens for dimensions | open | `src/labd/display/mod.rs:147` · W044 |
| N19 | PNG conversion runs on async workers | open | `src/labd/hypervisor/vmlab_hv/display.rs:72` · W044 |
| N20 | GPU captures still use RFB | open | `src/labd/display/mod.rs:122` · W044 |
| N21 | Button state changes before successful delivery | open | `src/labd/hypervisor/vmlab_hv/display.rs:100` · W045 |
| N22 | Pointer events repeat unchanged button masks | open | `hv/crates/vmlab-hv-display/src/rfb.rs:179` · W045 |
| N23 | Ungrabbed keyboard input is lost | open | `hv/crates/vmlab-hv-viewer/src/input.rs:247` · W046 |
| N24 | Native viewer inherits terminal and session | open | `src/viewer.rs:50` · W047 |
| N25 | Target substitution precedes whitespace splitting | open | `src/viewer.rs:214` · W047 |
| N26 | Arbitrary fallback port can underflow display number | open | `src/cli/console.rs:164` · W047 |
| N27 | Letterbox input deliberately clamps to guest bounds | not a fault | `hv/crates/vmlab-hv-viewer/src/input.rs:290` |
| N28 | Viewer depends on server pidfd availability | open | `hv/crates/vmlab-hv-viewer/src/connection.rs:99` · W046 |
| N29 | Stale CPU fallback can cause repeated reconnects | open | `hv/crates/vmlab-hv-display/src/core.rs:951` · W048 |
| N30 | VNC capital letters depend on Shift handling | open | `src/labd/display/keymap.rs:52` · W045 |

## [firmware.md](firmware.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F1 | The firmware debug port writes the serial log past its cap | fixed | #736 |
| F2 | Turning secure boot on later boots the old variable store | fixed | #734 |
| F3 | aarch64 secure boot keeps its variables on guest-writable flash | fixed | #735 |
| F4 | A read-only VARS template gives a store the VM cannot open | fixed | #805 |
| F5 | A failed first copy leaves a partial store | fixed | #740 |
| F6 | An x86 store of another layout is selected and then refused | fixed | #806 |
| F7 | Direct kernel boot does not check the initrd against low RAM | fixed | #855 |
| F8 | The iPXE build keeps stale local headers | fixed | #855 |
| F9 | Recorded firmware hashes are never compared with a build | fixed | #737 |
| N1 | Debian PK and KEK are the documented defaults | not a fault | `guest/secureboot/README.md:115` |
| N2 | Unsigned option ROM policy is documented | not a fault | `guest/SECUREBOOT.md:62` |
| N3 | Arm secure variable store lacks x86 refresh | open | `guest/fetch-firmware.sh:188` · W049 |
| N4 | Archive hashes identify inputs independently of labels | not a fault | `guest/build-ovmf.sh:11` |
| N5 | Failed checks can leave bad cached archives | open | `guest/build-ovmf.sh:24` · W050 |
| N6 | DMA length can occupy a vCPU for a long transfer | open | `hv/crates/vmlab-hv-firmware/src/fw_cfg.rs:267` · W051 |
| N7 | Shadow SMI byte writes have no observed effect | not a fault | `hv/crates/vmlab-hv-vmm/src/smm/fwcfg.rs:147` |
| N8 | Flash protection errors persist until cleared as designed | not a fault | `hv/crates/vmlab-hv-devices/src/pflash/mod.rs:94` |
| N9 | Snapshot JSON expands fw_cfg file bytes | open | `hv/crates/vmlab-hv-firmware/src/fw_cfg.rs:391` · W051 |
| N10 | Default SMBIOS UUID is zero | open | `hv/crates/vmlab-hv-firmware/src/smbios.rs:24` · W052 |
| N11 | Flash restore overwrites VARS in place | open | `hv/crates/vmlab-hv-devices/src/pflash/mod.rs:283` · W053 |
| N12 | Cloning firmware state is part of freeze semantics | not a fault | `src/freeze/plan.rs:185` |
| N13 | Persistent guest boot order deliberately survives | not a fault | `guest/OVMF.md:50` |
| N14 | Memory attribute workaround preserves old shim support | not a fault | `guest/build-ovmf.sh:95` |
| N15 | Firmware guide still describes a pinned external revision | open | `guest/OVMF.md:171` · W054 |
| N16 | Secure debug firmware is supported and serial output is capped | not a fault | `hv/crates/vmlab-hv-vmm/src/serial_log.rs:15` |

## [fuzz-coverage.md](fuzz-coverage.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| N1 | FUSE sandbox target pending | open | `fuzz/Cargo.toml:1` · W055 |
| N2 | Block and storage device model coverage pending | open | `fuzz/Cargo.toml:1` · W056 |
| N3 | Channel record coverage pending | open | `guest/agent-proto/fuzz/Cargo.toml:1` · W057 |
| N4 | Snapshot section and device restore coverage pending | open | `fuzz/Cargo.toml:1` · W058 |
| N5 | Layer flatten and archive unpack coverage pending | open | `fuzz/Cargo.toml:1` · W059 |
| N6 | Recorder and RFB coverage pending | open | `fuzz/Cargo.toml:1` · W060 |
| N7 | X11, virtual TCP and legacy agent coverage pending | open | `fuzz/Cargo.toml:1` · W061 |
| D1 | Packed VARS lacked a decompression cap | fixed | #481 |
| D2 | Snapshot reader could allocate without a machine bound | fixed | #612 |
| D3 | Empty or short cursor buffers reached drawing | fixed | #717 |
| D4 | RFB lengths controlled allocations | fixed | #637 |
| O1 | Control lines are unbounded | open | `guest/cinit/src/ctl.rs:236` · W062 |
| O2 | Frame harness omits socket-backed NAT | open | `src/fuzzing.rs:1` · W061 |
| O3 | Workflow timeout change was a run note | not a fault | `.github/workflows/parser-fuzz.yml:18` |
| O4 | Separate lockfile is intentional | not a fault | `fuzz/Cargo.lock:1` |

## [guest-agents.md](guest-agents.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F1 | A pull truncates the host destination before the guest file is known to exist | fixed | #463 (`12cfd73e`) |
| F2 | An inline push writes its bytes to one predictable file in the shared temp directory | fixed | #469 (`fe8fde4d`) |
| F3 | A collected exec holds all guest output in host memory without a limit | fixed | #483 (`d4031d77`) |
| F4 | The host does not enforce the receive window, so one channel can queue 2048 full frames | fixed | #484 (`cf46b55f`) |
| F5 | One channel with a slow consumer stops the host reader for 10 seconds | fixed | #506 (`2d06574f`) |
| F6 | A full input queue of one session blocks the whole guest agent | fixed | #507 (`d91d3887`) |
| F7 | A pull trusts the size in the guest's `stat`, so a guest can fill the host disk | fixed | #468 (`3115fcad`) |
| F8 | A file request on a FIFO or a device takes a guest worker thread for good | fixed | #508 (`4a8a071e`) |
| F9 | An exec does not report its exit while a background child holds its output pipe | fixed | #526 (`5ca3154b`) |
| F10 | An exec with stdin can deadlock, and the timeout does not cover it | fixed | #509 (`ee4d737a`) |
| F11 | The ctl reader ends for good on one line that is too long or not UTF-8 | fixed | #510 (`caa7042f`) |
| F12 | File names that are not UTF-8 are changed in a directory listing | fixed | #811 (`67610fd7`) |
| F13 | `realpath` in a container answers a path of the micro-VM, not of the container | fixed | #525 (`53c726f1`) |
| F14 | A tail or event-log stream damages a UTF-8 character that crosses two frames | fixed | #812 (`57e36cc8`) |
| F15 | Any record on a file channel renews the watchdog, also one that answers nothing | fixed | #813 (`e3e3f3f0`) |
| F16 | A protocol version mismatch is reported as "no agent answered" | fixed | #814 (`6c4c027d`) |
| F17 | The legacy agent drops a channel id of 2^31 or more from its replies, and accepts id 0 | fixed | #815 (`2b7ddd3a`) |
| N1 | Front drains repeatedly shift decoded records | open | `guest/agent-proto/src/lib.rs:340` · W063 |
| N2 | Large watch frames materialize many records | open | `guest/agent-proto/src/watch.rs:54` · W063 |
| N3 | su receives the account without an option terminator | open | `guest/agent/src/unix/login.rs:474` · W064 |
| N4 | PAM script places environment in process arguments | open | `guest/agent/src/unix/login.rs:443` · W064 |
| N5 | Root selects a login without password authentication | not a fault | `guest/agent/src/unix/login.rs:474` |
| N6 | Terminal socket access depends on umask and directory privacy | open | `src/labd/vm_agent.rs:3254` · W065 |
| N7 | Directory iteration errors are skipped | open | `guest/agent/src/fileops.rs:407` · W066 |
| N8 | Legacy JSON nesting consumes native stack | open | `guest/agent-legacy/src/json.c:84` · W067 |
| N9 | Legacy integer parsing and window updates can wrap | open | `guest/agent-legacy/src/json.c:313` · W067 |
| N10 | Windows conversion accepts overlong encodings | open | `guest/agent-legacy/src/plat_win32.c:101` · W067 |
| N11 | Root path resolution relies on micro-VM isolation | not a fault | `guest/agent/src/unix/in_root.rs:1` |
| N12 | Repeated hello could change session identity | fixed | `6c4c027d1` |
| N13 | Guest strings reach host output without consistent escaping | open | `src/scripting/mod.rs:683` · W068 |

## [guest-agents-2.md](guest-agents-2.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| G1 | An X11 app session lets its account turn any guest file into its own, as root | fixed | #939 (`e171b7c5`) |
| G2 | Every local account of a Windows guest can replace the SYSTEM agent | fixed | #940 (`576fd315`) |
| G3 | Closing an exec kills only its first process, and on two routes not even that | fixed | #943 (`e7b625b0`) |
| G4 | `AgentSession::recv` is not safe to cancel, and four `select!` loops cancel it | fixed | #944 (`ee31342d`) |
| G5 | An exec's background child is killed by SIGPIPE two seconds after the exec ends | fixed | #943 (`e7b625b0`) |
| G6 | An honest guest loses an exec channel when stdout and stderr interleave behind a slow consumer | fixed | #944 (`ee31342d`) |
| G7 | The Windows agent does not refuse a NUL in an argument, a variable or a working directory | fixed | #945 (`90957c59`) |
| G8 | A pull fails for a destination whose name is near the file name limit | fixed | #945 (`90957c59`) |
| G9 | A pull needs write access to the destination's directory, not only to the destination | fixed | #945 (`90957c59`) |
| N1 | Free-space reserve can exclude small pulls or disappear on measurement failure | open | `src/labd/vm_agent.rs:439` · W069 |
| N2 | Dangling destination link is replaced on pull | open | `src/labd/vm_agent.rs:1389` · W069 |
| N3 | Working directory is entered before credential drop | open | `guest/agent/src/unix/mod.rs:704` · W064 |
| N4 | Numeric PAM identity may lack a passwd entry | open | `guest/agent/src/unix/login.rs:331` · W064 |
| N5 | Time updates open files for writing | open | `guest/agent/src/fileops.rs:359` · W070 |
| N6 | Protocol mismatch stops control reader even after boot | open | `src/labd/container_ctl.rs:124` · W071 |
| N7 | Windows time adjustment can mimic a reboot | open | `src/labd/boot_id.rs:58` · W072 |
| N8 | Directory iterator errors still disappear | open | `guest/agent/src/fileops.rs:407` · W066 |
| N9 | Session sockets change mode only after bind | open | `src/labd/app_share.rs:448` · W004 |

## [install-release.md](install-release.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F1 | The capability grant can be steered onto another file | fixed | #607 (`0a0ad460`) |
| F2 | Every local user who can reach the helper gets its capabilities | fixed | #608 (`737402aa`) |
| F3 | A release is built from caches that any build on the host can write | fixed | #634 (`c506aef4`) |
| F4 | The documented vmlab-hv install checks the bundle against an unsigned sidecar | fixed | #635 (`d17aa5b1`) |
| F5 | An old helper keeps its capabilities beside a new vmlab | fixed | #636 (`b449e0b3`) |
| F6 | Replacing the binary is not atomic and can leave a broken one | fixed | #799 (`caf569c1`) |
| F7 | The provenance names HEAD while untracked files change the build | fixed | #800 (`219e052e`) |
| F8 | Publishing does not check the signature it uploads | fixed | #797 (`4cdadf29`) |
| F9 | Every release build drops `--locked` | fixed | #798 (`c5febc85`) |
| F10 | `just guest-install` merges over an old guest directory | fixed | #801 (`976928e6`) |
| F11 | The manual describes the guest bundle check and its builder wrongly | fixed | #868 (`f4706593`) |
| N1 | Installer lacked operator verification key | fixed | `1494fd622` |
| N2 | Legacy CI identity remains a signature fallback | open | `install.sh:302` · W073 |
| N3 | Required cosign version is not enforced | open | `install.sh:244` · W073 |
| N4 | Invalid preferred signature fails closed | not a fault | `install.sh:286` |
| N5 | Grant path needed isolation from replacement | fixed | #1095 |
| N6 | Main executable mode depends on umask | open | `install.sh:367` · W074 |
| N7 | Prerelease API failures resemble missing releases | open | `install.sh:221` · W075 |
| N8 | Local tags do not establish remote availability | open | `scripts/release-local.sh:149` · W076 |
| N9 | Display reuse by input hash is intentional under card 444 | not a fault | `guest/package.sh:131` |
| N10 | Site deployment from main is the installer distribution model | not a fault | `.github/workflows/deploy-site.yml:73` |

## [install-release-2.md](install-release-2.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F12 | A release builds and signs in whatever image the tag names at that moment | fixed | #1096 (`f36d4cd1`) |
| F13 | The hypervisor bundle takes built binaries from a cache in the checkout | fixed | #1096 (`f36d4cd1`) |
| F14 | The grant hands the capable helper to the owner of the bin directory | fixed | #1095 (`fc7dfe14`) |
| F15 | A failed or interrupted guest swap deletes the old guest directory | fixed | #1097 (`958b9edf`) |
| F16 | The version is counted from the nearest tag that HEAD reaches, not from the newest version | fixed | #1098 (`da2de1eb`) |
| F17 | A download that fails is taken for a file that the release does not have | fixed | #1098 (`da2de1eb`) |
| F18 | The installer's report describes QEMU as the x86 hypervisor | fixed | #1098 (`da2de1eb`) |
| N11 | Historical main lacked release verification key | fixed | `1494fd622` |
| N12 | Unsigned publication only warns | open | `scripts/release-publish.sh:72` · W077 |
| N13 | Per-asset checksum files are uploaded unchecked | open | `scripts/release-publish.sh:48` · W077 |
| N14 | Guest marker is written without a reader | open | `install.sh:583` · W078 |
| N15 | Failed guest download leaves mixed versions | open | `install.sh:624` · W078 |
| N16 | Fetch can move assets into existing directories | open | `install.sh:328` · W079 |
| N17 | Interrupted grant may leave staging files | open | `install.sh:450` · W079 |
| N18 | Binary and helper replacement are separate | open | `install.sh:390` · W078 |
| N19 | Verification errors all report a key mismatch | open | `scripts/release-sign.sh:69` · W077 |
| N20 | Non-version tags such as vnext matched the version selector | fixed | `da2de1ebe` |
| N21 | Provenance start records preparation after build | open | `scripts/release-assets.py:80` · W080 |
| N22 | Generic base URL variable can affect display inputs | open | `scripts/release-display-from.sh:33` · W080 |

## [lab-lifecycle.md](lab-lifecycle.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F1 | No single-instance guard | fixed | #546 (`a8c722a7`) |
| F2 | A stop does not close the lab to starts | fixed | #547 (`d624bcca`) |
| F3 | No supervisor is read as no registration | fixed | #557 (`13643923`) |
| F4 | Destroy does not exclude a start | fixed | #547 (`d624bcca`) |
| F5 | The orphan reaper crosses environments | fixed | #559 (`5e910a24`) |
| F6 | The release deadline is shorter than a graceful stop | fixed | #560 (`41423c28`) |
| F7 | A daemon that does not answer is taken for dead | fixed | #561 (`b956cf07`) |
| F8 | A global segment's reference count is anonymous | fixed | #571 (`361e53bd`) |
| F9 | Adopted labs lose their global segments | fixed | #571 (`361e53bd`) |
| F10 | Orphans are reaped only through a registry entry | fixed | #869 (`59da9a3d`) |
| F11 | A signal does not close the supervisor | fixed | #572 (`bc5a7954`) |
| F12 | Two restarts of one daemon | fixed | #573 (`338ac984`) |
| F13 | A `stopping` entry is not adopted | fixed | #574 (`b478a50b`) |
| F14 | An unreadable registry is an empty one | fixed | #574 (`b478a50b`) |
| N1 | Registry and state renames lack durable sync | open | `src/supervisor/registry.rs:113` · W081 |
| N2 | Scope-wide termination races orderly shutdown | open | `src/lifecycle.rs:92` · W082 |
| N3 | Further termination signals are ignored during shutdown | open | `src/lifecycle.rs:92` · W082 |
| N4 | Startup deadline leaves the child running | open | `src/supervisor/mod.rs:932` · W083 |
| N5 | Per-lab locks accumulate across names | open | `src/supervisor/mod.rs:716` · W083 |
| N6 | Startup failures are reported as crashes | open | `src/supervisor/mod.rs:643` · W083 |
| N7 | Silent supervisor is diagnosed as shutting down | open | `src/cli/daemon.rs:43` · W084 |
| N8 | Release now precedes offline deletion but per-machine runtime cleanup is absent | open | `src/cli/lab.rs:582` · W085 |

## [lab-lifecycle-2.md](lab-lifecycle-2.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F15 | The reported stop wait leaves out the syncer's last pass | fixed | #982 (`8860971c`) |
| F16 | Orphans are reaped with SIGKILL only | fixed | #982 (`8860971c`) |
| F17 | An aborted start leaves `Starting` and an unowned hypervisor | fixed | #980 (`7bb81fce`) |
| F18 | A daemon restart ends a daemon that works on stopped machines | fixed | #983 (`34182df1`) |
| F19 | A daemon that accepts and does not answer wedges the supervisor | fixed | #983 (`34182df1`) |
| F20 | Adoption marks a successor daemon failed | fixed | #983 (`34182df1`) |
| F21 | `vm stop` and `vm restart` still cross a start | fixed | #980 (`7bb81fce`) |
| F22 | `lab destroy` removes the directory first, and a failed release is ignored | fixed | #981 (`eb0f852f`) |
| N9 | Ping failure is still treated as shutdown | open | `src/cli/daemon.rs:35` · W084 |
| N10 | Registry lock held through orphan reap | fixed | `1013b3da4` |
| N11 | Socket acquisition sleeps and connects synchronously | open | `src/proto/server.rs:157` · W086 |
| N12 | Deferred refresh can outlive rejected starts | open | `src/labd/lab.rs:2035` · W087 |
| N13 | SMB setup can outlive cancelled startup | open | `src/labd/lab.rs:2944` · W087 |
| N14 | Shutdown joins one snapshot of registered tasks | open | `src/lifecycle.rs:64` · W088 |
| N15 | Registry persistence failures are discarded | open | `src/supervisor/registry.rs:107` · W081 |
| N16 | Workspace setup follows release of start lock | open | `src/labd/lab.rs:1596` · W087 |

## [labd-sync.md](labd-sync.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F1 | A failed guest `readdir` during a walk deletes host files | fixed | #384 (`f6bbf02e`) |
| F2 | A guest-planted rule-file symlink discloses host files to the guest | fixed | #385 (`370f535a`) |
| F3 | A restore neither flushes nor refuses on unsynced guest work | fixed | #390 (`4458fcbb`) |
| F4 | A re-seed never completes while the tree holds a path it skips | fixed | #403 (`c39af645`), #957 |
| F5 | A halted workspace keeps every path the guest reports | fixed | #404 (`957aa2df`) |
| F6 | A change with no settled event is carried, so the debounce is bypassed | fixed | #418 (`978a4aca`) |
| F7 | A guest delete across a prune-list reopen is undone | fixed | #419 (`0b0500a3`) |
| F8 | An ignore rule written in the guest applies one pass late | fixed | #869 (`59da9a3d`) |
| F9 | A directory named like a rule file fails every pass | fixed | #434 (`53431d66`) |
| F10 | A host file name that is not UTF-8 is trouble on every pass | fixed | #436 (`3c263408`) |
| F11 | A directory left standing comes back on the side that deleted it | fixed | #435 (`7a52843d`) |
| N1 | Repository configuration and hooks sync both ways | open | `src/labd/workspace/ignore.rs:69` · W089 |
| N2 | Guest links can carry arbitrary host targets | open | `src/labd/workspace/apply.rs:523` · W089 |
| N3 | Destination edits can race the final rename | open | `src/labd/workspace/apply.rs:601` · W090 |
| N4 | Host watcher loss silently ended the loop | fixed | `67f67fdee` |
| N5 | Full walks discard cached hashes | open | `src/labd/workspace/syncer.rs:2225` · W091 |
| N6 | Ledger writes lack durable sync | open | `src/labd/workspace/ledger.rs:437` · W092 |
| N7 | Windows-incompatible names fail late | open | `src/labd/workspace/apply.rs:78` · W093 |
| N8 | Guest unmount can lose watch coverage | open | `guest/agent/src/watch/inotify.rs:110` · W094 |
| N9 | Oversize local copy can block guest resolution | open | `src/labd/workspace/apply.rs:684` · W095 |
| N10 | Diff accepts a caller-selected path under host authority | not a fault | `src/labd/workspace/diff.rs:175` |
| N11 | Agent digest follows final links | open | `guest/agent/src/fileops.rs:498` · W096 |
| N12 | Same-size same-tick edits can evade the cache | open | `src/labd/workspace/scan.rs:186` · W091 |
| N13 | Flush can wait one bounded quiet interval on stop | not a fault | `src/labd/workspace/syncer.rs:1362` |

## [labd-sync-probes.md](labd-sync-probes.md)

The probes reproduce cases from [labd-sync.md](labd-sync.md). Rows use the parent finding codes and current dispositions.

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F1 | A failed guest `readdir` during a walk deletes host files | fixed | f1 · #384 (`f6bbf02e`) |
| F2 | A guest-planted rule-file symlink discloses host files to the guest | fixed | f2 · #385 (`370f535a`) |
| F3 | A restore neither flushes nor refuses on unsynced guest work | fixed | f3 · #390 (`4458fcbb`) |
| F4 | A re-seed never completes while the tree holds a path it skips | fixed | f4 · #403 (`c39af645`), #957 |
| F5 | A halted workspace keeps every path the guest reports | fixed | f9 · #404 (`957aa2df`) |
| F6 | A change with no settled event is carried, so the debounce is bypassed | fixed | f5 · #418 (`978a4aca`) |
| F7 | A guest delete across a prune-list reopen is undone | fixed | f8 · #419 (`0b0500a3`) |
| F8 | An ignore rule written in the guest applies one pass late | fixed | f6 · #869 (`59da9a3d`) |
| F9 | A directory named like a rule file fails every pass | fixed | f2b · #434 (`53431d66`) |
| F10 | A host file name that is not UTF-8 is trouble on every pass | fixed | f10 · #436 (`3c263408`) |
| F11 | A directory left standing comes back on the side that deleted it | fixed | f7 · #435 (`7a52843d`) |

## [labd-sync-2.md](labd-sync-2.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F12 | The bulk-delete guard counts one pass, so a deletion in slices gets through | fixed | #952 (`5c4cd0f0`) |
| F13 | An absence nothing saw is deleted on the host after a host edit is taken back | fixed | #953 (`9552548e`) |
| F14 | A host directory deleted and made again is not watched | fixed | #956 (`a849079a`) |
| F15 | A guest file made while a re-seed runs is never seen | fixed | #956 (`a849079a`) |
| F16 | An oversize guest file is forgotten, and no bracket refuses on it | fixed | #957 (`fa70d598`) |
| F17 | A rule line the glob parser refuses fails every pass | fixed | #960 (`e6a0626d`) |
| F18 | A rule file has no bound, and the prune list is quadratic in its lines | fixed | #960 (`e6a0626d`) |
| F19 | F4's fix is incomplete: a refused symlink or a case collision holds a re-seed for ever | fixed | #957 (`fa70d598`) |
| F20 | A guest symlink whose `lstat` size is not its target length cannot be replaced | fixed | #960 (`e6a0626d`) |
| N14 | Pull carries guest permission bits | open | `src/labd/workspace/guest.rs:174` · W031 |
| N15 | Prune prefixes can suppress file reports | open | `guest/agent/src/watch/mod.rs:177` · W097 |
| N16 | Unmatched resolution paths disappear silently | open | `src/labd/lab.rs:4201` · W029 |
| N17 | Walk changes lack a quiet period | open | `src/labd/workspace/watcher.rs:328` · W098 |
| N18 | Missing parents cause delayed placement retries | open | `src/labd/workspace/apply.rs:863` · W098 |
| N19 | Persistent locks trigger repeated scans | open | `src/labd/workspace/syncer.rs:1492` · W099 |
| N20 | Named special files can block diff | open | `src/labd/workspace/diff.rs:211` · W033 |
| N21 | Oversize files can survive guest rewind | open | `src/labd/workspace/reseed.rs:125` · W100 |
| N22 | Host scan opens paths without no-follow protection | open | `src/labd/workspace/scan.rs:577` · W096 |

## [labd-sync-2-probes.md](labd-sync-2-probes.md)

The probes reproduce cases from [labd-sync-2.md](labd-sync-2.md). Rows use the parent finding codes and current dispositions.

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F12 | The bulk-delete guard counts one pass, so a deletion in slices gets through | fixed | p6, p6b · #952 (`5c4cd0f0`) |
| F13 | An absence nothing saw is deleted on the host after a host edit is taken back | fixed | p3, p3b · #953 (`9552548e`) |
| F14 | A host directory deleted and made again is not watched | fixed | p1, p1b · #956 (`a849079a`) |
| F15 | A guest file made while a re-seed runs is never seen | fixed | p5 · #956 (`a849079a`) |
| F16 | An oversize guest file is forgotten, and no bracket refuses on it | fixed | p8 · #957 (`fa70d598`) |
| F17 | A rule line the glob parser refuses fails every pass | fixed | p2 · #960 (`e6a0626d`) |
| F18 | A rule file has no bound, and the prune list is quadratic in its lines | fixed | p9 · #960 (`e6a0626d`) |
| F20 | A guest symlink whose `lstat` size is not its target length cannot be replaced | fixed | p10 · #960 (`e6a0626d`) |

## [legacy-agents.md](legacy-agents.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F1 | On Windows a character outside the ANSI code page becomes `?`, which is a wildcard | fixed | #715 (`dbf8f37a`) |
| F2 | On DOS an exec with a `cwd` that does not exist runs in the agent's directory | fixed | #721 (`3ab917f0`) |
| F3 | The NT install puts a SYSTEM service binary in a directory with inherited permissions | fixed | #716 (`ac289f11`) |
| F4 | A second connect while a DOS or TempleOS command runs cuts the first command's session after 22 s | fixed | #758 (`e9357942`) |
| F5 | On DOS `opened` is sent after the command has ended, so a command longer than 60 s is reported as not started | fixed | #847 (`de1f70f4`) |
| F6 | A host frame that is cut short makes the agent deaf for up to 64 KiB of later bytes, hellos included | fixed | #722 (`2548f148`) |
| F7 | `VmlabAgentInstall` on a TempleOS guest that already runs the agent starts a second agent on the same UART | fixed | #759 (`9fbe425f`) |
| F8 | `close` and `hello` kill only the direct child of an exec, so what it started keeps running | fixed | #723 (`cd8fa3f6`) |
| F9 | A `shutdown` request ends the agent even when the guest does not shut down | fixed | #848 (`fa2c773e`) |
| F10 | On DOS an environment override deletes the variable for every later command | fixed | #847 (`de1f70f4`) |
| F11 | A NUL in an argument or an environment key changes the command without an error | fixed | #848 (`fa2c773e`) |
| F12 | The TempleOS agent cuts captured output at 65535 bytes without a sign | fixed | #866 (`56897f9b`) |
| F13 | On old Linux a `cwd` that does not exist, or a missing program, gives `opened` and exit 127 with no text | fixed | #866 (`56897f9b`) |
| N1 | Announcement timing counts sleeps | open | `guest/agent-legacy/src/agent.c:698` · W101 |
| N2 | DOS parser stack budget remains unverified | open | `guest/build-agent-legacy.sh:157` · W067 |
| N3 | DOS fallback reports shell status | open | `guest/agent-legacy/src/plat_dos.c:147` · W102 |
| N4 | Port reclamation can mistake contention for serial mouse | open | `guest/agent-legacy/src/plat_win32.c:979` · W103 |
| N5 | Port registry values lack type checks | open | `guest/agent-legacy/src/plat_win32.c:1034` · W103 |
| N6 | Unknown shutdown mode selects power-off | open | `guest/agent-legacy/src/plat_dos.c:476` · W104 |
| N7 | Installer relies on FIND status across DOS versions | open | `src/template/bootstrap/INSTALL.BAT:22` · W102 |
| N8 | Windows 9x reinstall starts another agent | open | `guest/agent-legacy/src/plat_win32.c:1221` · W103 |
| N9 | Service stop closes a port from another thread | open | `guest/agent-legacy/src/plat_win32.c:1099` · W103 |
| N10 | Any serial byte advances handshake | open | `src/labd/vm_agent.rs:3011` · W101 |
| N11 | TempleOS string escapes differ from JSON | open | `guest/agent-templeos/VmlabAgt.HC:246` · W105 |
| N12 | TempleOS power comment names old chipset | open | `guest/agent-templeos/VmlabAgt.HC:684` · W106 |
| N13 | Agent socket accepts the first client under umask permissions | open | `hv/crates/vmlab-hv-devices/src/serial/socket.rs:22` · W107 |
| N14 | Reset on hello terminates old commands by design | not a fault | `guest/agent-legacy/src/agent.c:512` |
| N15 | DOS power actions omit cache flush | open | `guest/agent-legacy/src/plat_dos.c:450` · W104 |
| N16 | TempleOS accepts trailing JSON bytes | open | `guest/agent-templeos/VmlabAgt.HC:201` · W105 |
| N17 | Win32 cleanup stalls the event loop | open | `guest/agent-legacy/src/plat_win32.c:809` · W108 |
| N18 | DOS spawn failures share exit 127 | open | `guest/agent-legacy/src/plat_dos.c:311` · W102 |
| N19 | README feature count omits clock service | open | `guest/agent-legacy/README.md:11` · W106 |
| N20 | FIFO backpressure preserves host bytes | not a fault | `hv/crates/vmlab-hv-devices/src/serial.rs:235` |

## [networking.md](networking.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F1 | A trunk segment name is a filesystem path | fixed | #466 (`4ed366d0`) |
| F2 | A fast-path tap outlives its XDP filter | fixed | #467 (`ca2b836b`) |
| F3 | NAT has no limit on flows or on `ping` subprocesses | fixed | #476 (`c489eb61`) |
| F4 | One stalled TCP flow blocks the whole gateway | fixed | #477 (`30faebe6`) |
| F5 | A NAT guest reaches the host's loopback | fixed | #460 (`c2b9e202`) |
| F6 | Tables learned from guest frames have no limit | fixed | #485 (`11152330`) |
| F7 | The redirect connection table: no limit, full scan per packet | fixed | #485 (`11152330`) |
| F8 | DHCP trusts `chaddr` | fixed | #501 (`06e6a2fa`) |
| F9 | No port is bound to its MAC or IP | fixed | #502 (`791a4f9d`), #614 |
| F10 | IP fragments evade port rules on routed traffic | fixed | #478 (`5bcd146e`) |
| F11 | The trunk listener before authentication | fixed | #479 (`626560dc`) |
| F12 | A dialed bridge outlives its segment | fixed | #529 (`8fc4f80f`) |
| F13 | A cross-host segment has two subnets, DHCP servers and gateways | fixed | #816 (`6d27b8f2`) |
| F14 | A global subnet index is never reused | fixed | #817 (`293a28c3`) |
| F15 | A failed global attach leaves state behind | fixed | #528 (`b8f2c3a9`) |
| F16 | Every machine start leaves a NIC listener behind | fixed | #527 (`ec5242fb`) |
| F17 | A sinkhole covers only A, AAAA and ANY | fixed | #818 (`25aa695a`) |
| F18 | A connection to the gateway address is dialed on the host's network | fixed | #520 (`7d0ad475`) |
| F19 | A DHCP option longer than 255 bytes | fixed | #819 (`76866e4a`) |
| F20 | A lab segment's DNS keeps the name of an ended lease | fixed | #820 (`63af5d3c`) |
| N1 | Weak PSKs are risky with client-first proof | open | `src/supervisor/trunk_auth.rs:60` · W009 |
| N2 | Host enumeration errors yield an empty address set | open | `src/net/nat/guard.rs:84` · W109 |
| N3 | Multicast destinations bypass local address matching | open | `src/net/nat/guard.rs:81` · W109 |
| N4 | Helper quotas apply per process by design | not a fault | `PRD-§9.1.1` |
| N5 | Removing a port leaves its devmap slot | open | `src/net/fastpath/engine.rs:89` · W110 |
| N6 | One accept error ends the NIC listener | open | `src/net/switch.rs:655` · W111 |
| N7 | Restart loses in-memory DHCP leases | open | `src/net/dhcp.rs:144` · W112 |
| N8 | UDP remotes share a forwarding loop | open | `src/net/nat/forward.rs:165` · W113 |
| N9 | IPv4 parsing omits checksum validation | open | `src/net/frame.rs:249` · W114 |
| N10 | Lease admission and reservation updates are separate | open | `src/supervisor/global.rs:535` · W112 |

## [networking-2.md](networking-2.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F21 | A DNS reply claims the MAC its query was sent to | fixed | #894 (`d6a0cb27`) |
| F22 | A MAC learned on a trunk is never given back | fixed | #898 (`28171801`) |
| F23 | The vTCP out-of-order queue: 65 535 entries, scanned per entry | fixed | #899 (`960a0675`) |
| F24 | One oversized frame ends a vmlab-hv NIC's writer | fixed | #900 (`e184915b`) |
| F25 | The accepting half loses DHCP and DNS when the dialer leaves | fixed | #913 (`e70d0fb0`) |
| F26 | Port isolation ends at a trunk | fixed | #898 (`28171801`) |
| F27 | A lease for an address in use makes the gateway drop its user | fixed | #900 (`e184915b`), `140417d6d` |
| F28 | A TCP port forward has no limit on connections | fixed | #899 (`960a0675`) |
| F29 | A guest still answers as the gateway | fixed | #895 (`309dbc4e`) |
| F30 | The gateway's MAC is not held on a global segment | fixed | #895 (`309dbc4e`) |
| F31 | NAT dials lab addresses on the host's network | fixed | #913 (`e70d0fb0`) |
| F32 | A SYN on a live flow gets no answer | fixed | #913 (`e70d0fb0`) |
| F33 | A sinkhole is passed through a CNAME | fixed | #913 (`e70d0fb0`) |
| N11 | Host traffic can enter an accelerated tap | open | `tap/src/lib.rs:136` · W115 |
| N12 | Tap comes up before filter attachment | open | `src/net/fastpath/helper/server.rs:224` · W115 |
| N13 | Peer segment creation has no aggregate quota | open | `src/supervisor/global.rs:1037` · W116 |
| N14 | Routed sources lack segment membership checks | open | `src/net/router.rs:198` · W117 |
| N15 | Pending ARP capacity is shared across destinations | open | `src/net/gateway.rs:325` · W117 |
| N16 | Active open timeout reports a dead task | open | `src/net/nat/vtcp.rs:964` · W118 |
| N17 | Zero MSS can stall a TCP flow | open | `src/net/nat/vtcp.rs:385` · W118 |
| N18 | Local suffix misses go upstream | open | `src/net/dns.rs:277` · W119 |

## [record-vision.md](record-vision.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F1 | A cursor of size zero panics the recorder and the recording is lost | fixed | #717 (`29e9c105`) |
| F2 | The recorder holds every overdue frame in memory, with no limit | fixed | #718 (`67568902`) |
| F3 | A stalled ffmpeg blocks `record stop`, `down` and `destroy` | fixed | #719 (`a570aae6`) |
| F4 | Two captures of one machine share one scratch file | fixed | #856 (`780d4692`) |
| F5 | The matcher returns the best of 8 coarse candidates, not the best match | fixed | #724 (`84fd9e5c`) |
| F6 | The match score ignores colour, brightness and contrast | fixed | #724 (`84fd9e5c`) |
| F7 | The OCR scratch file has a predictable name in the shared temp directory | fixed | #720 (`2efe6926`) |
| F8 | A cancelled or timed-out OCR leaves tesseract running and its file behind | fixed | #760 (`bfc54ea1`) |
| F9 | A large duration panics `Settings::resolve` | fixed | #856 (`780d4692`) |
| F10 | The match threshold is not checked | fixed | #857 (`d6e6e86f`) |
| F11 | A text match carries the click point (0, 0) | fixed | #857 (`d6e6e86f`) |
| N1 | Interrupted MP4 may lack its index | open | `src/record/encoder.rs:153` · W120 |
| N2 | Timeline retains inputs even when unused | open | `src/record/core.rs:481` · W121 |
| N3 | Pixel comparison runs under a synchronous lock | open | `src/record/core.rs:376` · W121 |
| N4 | Coarse image search allocated per candidate | fixed | `84fd9e5c1` |
| N5 | Launch holds registry lock across connection | open | `src/labd/record.rs:173` · W122 |
| N6 | Self-termination delays stopped events | open | `src/labd/record.rs:310` · W122 |
| N7 | Lossy output path conversion can change target | open | `src/record/encoder.rs:182` · W120 |
| N8 | No independent byte budget for long recordings | open | `src/record/executor.rs:208` · W123 |
| N9 | Zero-size OCR crops pass planning | open | `src/vision/ocr.rs:135` · W124 |
| N10 | Flat templates used a special grayscale score | fixed | `84fd9e5c1` |
| N11 | Screen resize can invalidate click coordinates | open | `src/labd/display/mod.rs:231` · W125 |
| N12 | Extreme pointer coordinates overflow debug arithmetic | open | `src/record/core.rs:745` · W126 |
| N13 | Resize can mix old pixels with new overlay positions | open | `src/record/core.rs:353` · W126 |
| N14 | Tesseract diagnostics drop stderr | open | `src/vision/ocr.rs:257` · W124 |

## [smb.md](smb.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F1 | A writable share that holds `.vmlab` gives the guest the whole host account | fixed | #606 (`d6776a18`) |
| F2 | One account for the whole lab | fixed | #609 (`36f3e2cf`) |
| F3 | The SMB password reaches the event history, the log and the `up` output | fixed | #615 (`dfd7e9d9`) |
| F4 | One `smb1` share relaxes every share, and SMB1 lets a guest plant symlinks | fixed | #610 (`d978d745`) |
| F4a | Mixed SMB1 and modern shares on one machine still select automatic signing | open | `src/smb/config.rs:284` · W238 |
| F5 | Any guest can change the lab's SMB password | fixed | #609 (`36f3e2cf`) |
| F6 | A `%` in a host path is expanded | fixed | #846 (`9e8178c1`) |
| F7 | The gateway redirect and the exposed port outlive `smbd` | fixed | #776 (`6665e537`) |
| F8 | Readiness still accepts another listener despite bind-log checks in #652 | open | `src/smb/server.rs:298` · W137 |
| F9 | A dead `smbd` is not noticed | fixed | #776 (`6665e537`) |
| F10 | An unreadable credential file means a new password at every start | fixed | #846 (`9e8178c1`) |
| F11 | Files a guest creates are executable on the host | fixed | #868 (`f4706593`) |
| N1 | Oplocks can obscure host edits | open | `src/smb/config.rs:353` · W127 |
| N2 | Fixed port pool limits concurrent servers across labs | open | `src/labd/share_plan.rs:28` · W128 |
| N3 | Concurrent ensure calls could race server startup | fixed | `b4bd8abc6` |
| N4 | User selection trusts environment first | open | `src/smb/config.rs:557` · W129 |
| N5 | Trailing separators and whitespace can change rendered paths | open | `src/smb/config.rs:463` · W130 |
| N6 | Legacy policy sets ineffective LANMAN options | open | `src/smb/config.rs:206` · W131 |
| N7 | Guest login script contains machine credentials | open | `src/smb/mount.rs:298` · W132 |
| N8 | Stale pid files retain runtime directories | open | `src/smb/server.rs:333` · W128 |
| N9 | Verify which metadata host writes can change | open | `src/smb/config.rs:353` · W127 |
| N10 | Windows-incompatible names and case collisions need testing | open | `src/smb/config.rs:232` · W130 |
| N11 | NAT enforces the session budget upstream | not a fault | `src/net/nat/mod.rs:181` |

## [smb-2.md](smb-2.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F12 | A `windows-9x` machine gets the modern Windows plan | fixed | #930 (`b8016937`) |
| F13 | The XP-era plan is one argv element | fixed | #930 (`b8016937`) |
| F14 | Share names that differ only in case become one section | fixed | #931 (`b4bd8abc`) |
| F15 | A rebuilt container loses its SMB coordinates | fixed | #931 (`b4bd8abc`) |
| F16 | The gateway route keeps the MAC of the first `up` | fixed | #931 (`b4bd8abc`) |
| F17 | A `%` in the lab's path is expanded | fixed | #928 (`d7deba3f`) |
| F18 | A container volume path is not checked for `%` | fixed | #928 (`d7deba3f`) |
| F19 | A dead `smbd` waits for the next start | fixed | #929 (`0a1265a7`) |
| F20 | The server start blocks a runtime worker | fixed | #929 (`0a1265a7`) |
| N12 | SMB3 Unix extensions rely on server defaults | open | `src/smb/config.rs:334` · W133 |
| N13 | Guard admits segment-wide exposed loopback ports | open | `src/net/nat/guard.rs:69` · W134 |
| N14 | XP mapping truncates folder targets to drive prefix | open | `src/smb/mount.rs:355` · W135 |
| N15 | Machines added on reload get a misleading empty mount plan | open | `src/smb/mod.rs:351` · W136 |
| N16 | Listener ownership remains unproven after bind checks | open | `src/smb/server.rs:298` · W137 |
| N17 | SMB1 password change refusal still needs live verification | open | `src/smb/server.rs:477` · W138 |
| N18 | Credential staging files can survive interruption | open | `src/smb/config.rs:115` · W139 |

## [snapshots.md](snapshots.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F1 | Offline snapshot operations do not exclude a start | fixed | #386 (`0b153aa6`) |
| F2 | Lookup by id before name | fixed | #387 (`b89f5735`) |
| F3 | Offline restore of several disks has no check and no way back | fixed | #388 (`68bb5861`) |
| F4 | A lab-wide restore stops half way | fixed | #389 (`822afb52`) |
| F5 | A failed online restore leaves a container paused | fixed | #405 (`b957a301`) |
| F6 | virtio-net restores the position of a stream that has moved | fixed | #406 (`5666f55d`) |
| F7 | A pending capture that cannot be cleared | fixed | #420 (`dd3a985e`) |
| F8 | A failed vmlab-hv save cleans nothing | fixed | #407 (`d0fd2893`) |
| F9 | A rollback checkpoint outlives a killed load | fixed | #421 (`96f0a8d9`) |
| F10 | An offline snapshot holds the disks only | fixed | #437 (`5b8a7932`) |
| F11 | The micro-VM's PM1a block is in no section | fixed | #794 (`b5eb0308`) |
| N1 | Restored ignored MSRs merge with live history | open | `hv/crates/vmlab-hv-vmm/src/snapshot.rs:1362` · W140 |
| N2 | Whole state is buffered alongside rollback checkpoint | open | `hv/crates/vmlab-hv-vmm/src/snapshot.rs:968` · W141 |
| N3 | Machine digest check follows disk switching | open | `hv/crates/vmlab-hv-vmm/src/snapshot.rs:944` · W141 |
| N4 | Stopped VM boots current disks before online load | open | `src/labd/vm.rs:2759` · W142 |
| N5 | QEMU resumed after failed snapshot load | fixed | `c014ff80d` |
| N6 | Incompatible optical media cause an explicit refusal | not a fault | `hv/crates/vmlab-hv-devices/src/ahci/mod.rs:1368` |
| N7 | Fixed XSAVE area and missing nested state limit fidelity | open | `hv/crates/vmlab-hv-vmm/src/snapshot.rs:722` · W143 |
| N8 | Version 2 recovery runs unconditionally on writable open | fixed | `30d3ba7aa` |
| N9 | Active L1 replacement is in place | open | `hv/crates/vmlab-disk/src/qcow2/snapshot.rs:459` · W144 |
| N10 | Container deletion treats transitional states as stopped | fixed | `0b153aa61` |

## [snapshots-2.md](snapshots-2.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F12 | A freeze-point restore is not reserved against a start or a destroy | fixed | #954 (`23d5061d`) |
| F13 | The lab-wide restore still stops half way on a machine-level refusal | fixed | #955 (`60eea30f`) |
| F14 | A refused online restore has already unplugged USB and ordered a re-seed | fixed | #958 (`62469b1d`) |
| F15 | A running delete of a snapshot one disk lacks is half done and keeps the record | fixed | #959 (`9ac3bb17`) |
| F16 | A freeze-point restore leaves the UEFI variables and the TPM at the present | fixed | #959 (`9ac3bb17`) |
| F17 | Two restores stop the machine before they check | fixed | #958 (`62469b1d`) |
| F18 | The recovery snapshot of an offline restore outlives a dead daemon | fixed | #961 (`b1519ad6`) |
| F19 | A destroy crosses a capture, and never clears the pending ones | fixed | #961 (`b1519ad6`) |
| F20 | Refusals that still leave a pending entry | fixed | #958 (`62469b1d`) |
| F21 | `vmlab-freeze-hold` can be a user's snapshot | fixed | #961 (`b1519ad6`) |
| N11 | Delete holds lab state lock across I/O | open | `src/labd/lab.rs:4950` · W145 |
| N12 | Hypervisor delete lacks operation guard | open | `hv/crates/vmlab-hv-vmm/src/snapshot.rs:1156` · W145 |
| N13 | Capture lifetime depends on caller | fixed | `b1519ad68` |
| N14 | Failed control resync reports failure after load | open | `src/labd/container.rs:1289` · W146 |
| N15 | Online machines resume individually during lab restore | open | `src/labd/lab.rs:4611` · W147 |
| N16 | Missing preboot VARS intentionally restores absence | not a fault | `src/labd/snapshot_state.rs:176` |
| N17 | Both online restore paths start stopped guests normally | open | `src/labd/vm.rs:2759` · W142 |

## [tcg.md](tcg.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F1 | The trace cache of one hart can hold more than 2 GiB of host memory | fixed | #769 (`12e3c2a5`) |
| F2 | A guest access outside the host's RAM is a host error and the hart cannot pass it | fixed | #770 |
| F3 | Writing the `seed` CSR is a host error | fixed | #771 |
| F4 | An ordinary store by the same hart cancels its LR reservation, against the model's setting | fixed | #774 |
| F5 | Jib text within the parser's nesting limits overflows the stack in `lower` | fixed | #772 (`e925f15a`) |
| F6 | The emitter writes a model that the generated crate cannot load | fixed | #775 |
| F7 | A loop that stores into its own code page never reuses a trace | fixed | #773 |
| F8 | `read_csr` and `write_csr` take an index past 12 bits and use another CSR | fixed | #771 |
| N1 | Repeated recording may be slower than interpretation | open | `hv/crates/vmlab-hv-tcg/src/cpu.rs:405` · W148 |
| N2 | Failed steps lack a continuation contract | open | `hv/crates/vmlab-hv-tcg/src/cpu.rs:249` · W149 |
| N3 | Transaction lock deliberately spans the trace | not a fault | `hv/crates/vmlab-hv-tcg/src/trace.rs:696` |
| N4 | Recording repeatedly reads environment | open | `hv/crates/vmlab-hv-tcg/src/cpu.rs:416` · W148 |
| N5 | Decode keys include memory generation | open | `hv/crates/vmlab-hv-tcg/src/decode.rs:8` · W148 |
| N6 | Stop reason cardinality is model-bounded | not a fault | `hv/crates/vmlab-hv-tcg/src/cpu.rs:431` |
| N7 | No recursive entry into the same trace was found | not a fault | `hv/crates/vmlab-hv-tcg/src/trace.rs:1449` |
| N8 | IR escape and type parsing accepts questionable input | open | `hv/crates/vmlab-hv-sail-ir/src/lib.rs:288` · W150 |
| N9 | Single-hart comparison uses global reservation generation | not a fault | `hv/crates/vmlab-hv-tcg/src/lockstep.rs:5` |
| N10 | Terminal is bounded and model does not enable HTIF | not a fault | `hv/crates/vmlab-hv-tcg/src/lib.rs:398` |

## [template-build.md](template-build.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F1 | The working directory is named from an unchecked name and version | fixed | #691 (`81c85657`) |
| F2 | A `url` source has no size limit and may be fetched over plain HTTP | fixed | #692 (`952b8c6f`) |
| F3 | The seal accepts a guest that was cut off | fixed | #697 (`13300ba5`) |
| F4 | A version without its variants hides the complete version below it | fixed | #860 (`b8f635a8`) |
| F5 | A build VM outlives a killed supervisor | fixed | #699 (`1d6116e7`) |
| F6 | Two builds of one template share one runtime directory | fixed | #698 (`102cc9bd`) |
| F7 | `template stop` during the seal is ignored | fixed | #860 (`b8f635a8`) |
| F8 | The sealed `agent_version` is not the version of the agent that answered | fixed | #860 (`b8f635a8`) |
| F9 | The cache serves a compressed file as the decompressed image | fixed | #778 (`6b7457f1`) |
| N1 | Definition assets can resolve beyond template root | open | `src/template/build.rs:1650` · W151 |
| N2 | Disk digest alone does not authenticate a build | open | `src/template/build.rs:2353` · W152 |
| N3 | Shutdown and flatten do not promise guest generalization | not a fault | `src/template/build.rs:32` |
| N4 | Login secrets persist through seal and push | open | `src/template/meta.rs:576` · W010 |
| N5 | Synthetic lab contains secret variables | open | `src/template/build.rs:2726` · W153 |
| N6 | Build state retains logs and event history | open | `src/labd/vm.rs:1135` · W153 |
| N7 | Cancellation can leave conversion running | open | `src/template/build.rs:1768` · W154 |
| N8 | Hashing runs synchronously in async build | open | `src/template/build.rs:666` · W154 |
| N9 | Verify removal exclusion during active variant builds | open | `src/template/build.rs:505` · W155 |
| N10 | Work directory uses declared version across different bases | open | `src/template/build.rs:466` · W155 |
| N11 | Decompressed artifact size lacks a ceiling | open | `src/template/artefact.rs:196` · W156 |
| N12 | Missing VERSION produces an unknown stamp | open | `src/agent_asset.rs:147` · W157 |

## [templates-registry.md](templates-registry.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F1 | A pull that brings a changed variant deletes the old overlay under its clones | fixed | #461 (`551bddae`) |
| F2 | `--overwrite` on pull and import replaces a version with no in-use check | fixed | #464 (`0183472f`) |
| F3 | One repository can fill the store slot another reference resolves to | fixed | #480 (`c8326757`) |
| F4 | The config blob's VARS file is decompressed with no limit | fixed | #481 (`27ab24d7`) |
| F5 | A template pull does not bound the chunk count or the total size | fixed | #482 (`e4f4f0df`) |
| F6 | The layer flatten is quadratic, unbounded, and cannot be cancelled | fixed | #503 (`e71febef`) |
| F7 | The store accepts a qcow2 with an external data file | fixed | #462 (`532f337d`) |
| F8 | `template login` destroys a docker config it cannot parse | fixed | #465 (`690c5baa`) |
| F9 | A hard link in a layer loses its target | fixed | #524 (`6ef7e3a7`) |
| F10 | The registry HTTP client has no timeout | fixed | #505 (`8c0238b0`) |
| F11 | Recorded digests are not compared with the content | fixed | #504 (`4747897b`) |
| F12 | Two pulls of one template at the same time | fixed | #522 (`7fca84a9`) |
| F13 | A cancelled pull removes the work directory under a running install | fixed | #521 (`b6b19159`) |
| F14 | Staging directories are never swept | fixed | #825 (`0dfc9076`) |
| F15 | The artefact cache: a shared `.part` file and an unchecked file name | fixed | #523 (`ad0a512f`) |
| F16 | A push onto a tag that holds a plain manifest drops its architecture | fixed | #826 (`0412d49f`) |
| F17 | The flatten drops PAX extended attributes | fixed | #827 (`2b477a8c`) |
| F18 | A 404 on a later page of a tag list returns an empty list | fixed | #828 (`3556f8a6`) |
| F19 | Strings from a registry reach the terminal unfiltered | fixed | #828 (`3556f8a6`) |
| N1 | Store installation lacks durable synchronization | open | `src/template/store.rs:714` · W158 |
| N2 | Index-selected manifest and config digests are unchecked | open | `src/oci/client.rs:717` · W159 |
| N3 | Transfer totals use unchecked addition | open | `src/oci/client.rs:1405` · W160 |
| N4 | Metadata quoting may change free text on reload | open | `src/template/meta.rs:933` · W161 |
| N5 | Import uses disk-backed WCL evaluation | open | `src/template/meta.rs:479` · W161 |
| N6 | Archive extraction has no total size budget | open | `src/template/store.rs:920` · W162 |
| N7 | Clone scan precedes removal lock | open | `src/supervisor/store.rs:213` · W163 |
| N8 | Multi-architecture push can lose concurrent index edits | open | `src/oci/client.rs:650` · W164 |
| N9 | Push buffers whole chunks across retries | open | `src/oci/client.rs:2119` · W165 |
| N10 | Reference parsing accepts malformed components | open | `src/oci/reference.rs:30` · W166 |
| N11 | Definition asset paths can escape template root | open | `src/template/build.rs:1652` · W151 |
| N12 | Pulled CPU and memory defaults lack upper limits | open | `src/qemu/resolve.rs:752` · W011 |
| N13 | Registry list updates share an unlocked temporary name | open | `src/template/registries.rs:119` · W167 |
| N14 | Duplicate variant names pass manifest handling | open | `src/oci/manifest.rs:416` · W159 |
| N15 | Authentication and transport share a retry budget | open | `src/oci/client.rs:1924` · W168 |
| N16 | Error classification matches 401 in arbitrary text | open | `src/supervisor/store.rs:684` · W168 |

## [templates-registry-2.md](templates-registry-2.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F20 | The overwrite replace guard reads the clones before the operation | fixed | #924 (`e1a5559b`) |
| F21 | The `registry` of a config blob names a pulled template | fixed | #925 (`04878277`) |
| F22 | A pulled variant's overrides are taken against the wrong base | fixed | #927 (`56883d8b`) |
| F23 | `template login` takes the password only on the command line | fixed | #926 (`af6ef1ed`) |
| F24 | `template login` replaces a symlinked docker config | fixed | #926 (`af6ef1ed`) |
| F25 | The start-up sweep misses two kinds of leftover | fixed | #927 (`56883d8b`) |
| N17 | Docker login writes can lose concurrent changes | open | `src/oci/auth.rs:321` · W169 |
| N18 | Layer emission trusts a second read | open | `src/oci/image/flatten.rs:417` · W170 |
| N19 | Pre-pull pin and post-pull exact selection differ | open | `src/oci/client.rs:1563` · W171 |
| N20 | Realm origin and scheme are unrestricted | open | `src/oci/client.rs:1966` · W172 |
| N21 | Foreign challenge token can enter registry cache | open | `src/oci/client.rs:1949` · W172 |
| N22 | Catalog fan-out is large despite page limits | open | `src/oci/client.rs:2280` · W173 |
| N23 | Whole chunks are buffered up to blob limit | open | `src/oci/client.rs:1232` · W165 |
| N24 | Variant digest is not compared with base digest | open | `src/oci/client.rs:1040` · W170 |

## [usb.md](usb.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F1 | An attach takes a device away from another VM that holds it | fixed | #662 (`11d44d89`) |
| F2 | A lab can take a mounted USB disk away from the host | fixed | #663 (`519ca35c`) |
| F3 | A guest stops its VMM with one UHCI queue head that nests itself | fixed | #664 (`ec021030`) |
| F4 | Blocking usbdevfs calls run under the xHCI lock | fixed | #668 (`f31eedaa`) |
| F5 | A forced stop leaves the host device without a driver | fixed | #669 (`855e7536`) |
| F6 | A guest returns the device to the host without a configuration | fixed | #843 (`c36b0a87`) |
| F7 | The filter for standard requests is passed with one changed bit | fixed | #785 (`100e8ef5`) |
| F8 | Stopping the control endpoint does not cancel its transfer | fixed | #844 (`2e057a20`) |
| F9 | Backend transfers outlive the slot, the configuration and a reset | fixed | #670 (`73e9a2e6`) |
| F10 | A detach that fails drops the tracking while the device stays held | fixed | #845 (`7da93286`) |
| F11 | One poll does unbounded work for the guest | fixed | #787 (`af91c06e`) |
| F12 | `wTotalLength` is trusted when the configuration descriptor is cut out | fixed | #786 (`446f60ee`) |
| F13 | Alternate settings of an old configuration are applied to the new one | fixed | #844 (`2e057a20`) |
| N1 | Host port is recorded but open uses bus and address | open | `hv/crates/vmlab-hv-vmm/src/control.rs:210` · W174 |
| N2 | Lab-local lock cannot reserve devices across labs | open | `src/labd/usb.rs:46` · W174 |
| N3 | Detach and release skip the attach lock | open | `src/labd/usb.rs:192` · W175 |
| N4 | Supervisor round trip holds operation lock | open | `src/labd/usb.rs:167` · W175 |
| N5 | Claim assumes contiguous interface numbers | open | `hv/crates/vmlab-hv-devices/src/usb/host/mod.rs:446` · W176 |
| N6 | Return reconnects all claimed interfaces | open | `hv/crates/vmlab-hv-devices/src/usb/host/mod.rs:468` · W176 |
| N7 | Return omits device reset | open | `hv/crates/vmlab-hv-devices/src/usb/host/device.rs:447` · W176 |
| N8 | Poll errors discard earlier completions | open | `hv/crates/vmlab-hv-devices/src/usb/host/mod.rs:386` · W177 |
| N9 | Isochronous packet count depends on selected packet size | open | `hv/crates/vmlab-hv-devices/src/usb/xhci.rs:1227` · W177 |
| N10 | USB methods appear on unsupported machine handles | open | `src/scripting/mod.rs:1309` · W178 |
| N11 | Module comments name the removed QEMU adapter | open | `src/usb/mod.rs:1` · W179 |

## [usb-2.md](usb-2.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F14 | A mounted btrfs disk is taken without `--force` | fixed | #1078 (`88dc6a7d`) |
| F15 | Stop Endpoint throws away a completed host transfer | fixed | #1079 (`89441d7c`) |
| F16 | An endpoint with Max Burst Size 4 or more is refused | fixed | #1080 (`841eb4f9`) |
| F17 | A forced stop waits behind a pending attach | fixed | #1081 (`ea77a915`) |
| F18 | A high-bandwidth isochronous TD is cut into packets | fixed | #1080 (`841eb4f9`) |
| F19 | `usb = true` on a `pc` machine fails at start | fixed | #1081 (`ea77a915`) |
| F20 | Device strings are printed raw | fixed | #1078 (`88dc6a7d`) |
| F21 | SET_INTERFACE leaves the old URBs in flight | fixed | #1079 (`89441d7c`) |
| N12 | Verify driver return on normal exit as well as kill | open | `hv/crates/vmlab-hv-devices/src/usb/host/mod.rs:956` · W180 |
| N13 | Slot transfer does not recheck root port enable or device identity | open | `hv/crates/vmlab-hv-devices/src/usb/xhci.rs:1080` · W181 |
| N14 | Unsolicited deletion events are not consumed | open | `src/labd/hypervisor/vmlab_hv/control.rs:101` · W182 |
| N15 | Distinct URB failures become stalls | open | `hv/crates/vmlab-hv-devices/src/usb/host/mod.rs:411` · W183 |
| N16 | Pending transfers repeatedly copy outbound data | open | `hv/crates/vmlab-hv-devices/src/usb/xhci.rs:1186` · W184 |
| N17 | Single configuration is assumed active | open | `hv/crates/vmlab-hv-devices/src/usb/host/device.rs:400` · W185 |
| N18 | Partial claim rollback leaves configuration ambiguous | open | `hv/crates/vmlab-hv-devices/src/usb/host/mod.rs:139` · W185 |
| N19 | One slow command delays other VM controls | open | `src/labd/hypervisor/vmlab_hv/control.rs:207` · W182 |
| N20 | Isochronous throughput depends on poll rate | open | `hv/crates/vmlab-hv-devices/src/usb/host/mod.rs:901` · W184 |
| N21 | Stopping a halted endpoint changes its state | open | `hv/crates/vmlab-hv-devices/src/usb/xhci.rs:866` · W181 |
| N22 | Controller reset omits device reset | open | `hv/crates/vmlab-hv-devices/src/usb/xhci.rs:1419` · W181 |
| N23 | Odd UHCI byte writes replace whole port register | open | `hv/crates/vmlab-hv-devices/src/usb/uhci.rs:324` · W186 |

## [virtio-devices.md](virtio-devices.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F1 | virtio-fs: a rename is not recorded, so a create at the old name re-points the renamed inode | fixed | #391 (`1a37fb61`), #893 |
| F2 | virtio-fs: after a restore, a handle whose file is gone accepts writes and reports success | fixed | #392 (`0cdc2d6a`) |
| F3 | virtio-fs: host `O_APPEND` is kept while `WRITEBACK_CACHE` is negotiated | fixed | #398 (`85d6eb37`) |
| F4 | virtio-sound: `PCM_INFO` allocates the guest's `size` field with no limit | fixed | #393 (`51b718c3`) |
| F5 | A descriptor chain is copied into host memory whole, with no limit (block, sound) | fixed | #393 (`51b718c3`) |
| F6 | An `avail.idx` far ahead makes the queue drain loop spin forever (block, virtio-fs, GPU) | fixed | #399 (`314a1c4e`) |
| F7 | virtio-fs: every directory handle caches the whole directory, with no limit | fixed | #400 (`b4b2a2d7`) |
| F8 | virtio-net: one frame larger than the guest's buffers stalls receive forever without mergeable buffers | fixed | #401 (`50402cd6`) |
| F9 | virtio-gpu: chains held for a vblank or a fence have no upper limit | fixed | #415 (`5e2b0a2c`) |
| F10 | virtio-gpu: guest backing entries have no total cap in 3D mode | fixed | #415 (`5e2b0a2c`) |
| F11 | virtio-fs: a device reset does not end the FUSE session | fixed | #402 (`cdd7f065`) |
| F12 | vhost-user-fs: a completion interrupt can be lost across a snapshot | fixed | #416 (`d58e9f78`) |
| F13 | virtio-fs: `READDIRPLUS` leaks a lookup reference and hides entries when the inode table is full | fixed | #417 (`1814e2bd`) |
| F14 | virtio-net on a TAP: one failed packet write or read latches `tap_error` for the life of the process | fixed | #431 (`0ea58b40`) |
| F15 | virtio-console: an in-place restore does not tell the guest the live host connection state | fixed | #833 (`a105f17a`) |
| F16 | virtio-console: a second host client on a busy port makes the worker spin | fixed | #432 (`bc51f6c5`) |
| F17 | virtio-sound: restored stream parameters are not validated, and `advance` then divides by zero | fixed | #430 (`6b3d66c8`) |
| F18 | virtio-console: control traffic stalls or is lost when `pending` is full | fixed | #833 (`a105f17a`) |
| F19 | virtio-fs: `SETATTR` with a size ignores the supplied handle | fixed | #433 (`11c407da`) |
| F20 | virtio-pci: the driver can change the feature set of a live device | fixed | #428 (`0073572a`), #897 |
| F21 | PCI root: a queue doorbell stays registered while memory decoding is off | fixed | #429 (`e34eb648`) |
| F22 | virtio-gpu: a fenced release after the loss of the host GPU is answered with an error | fixed | #868 (`f4706593`) |
| F23 | virtio-console: used length is reported for chains the device only read | fixed | #834 (`ea995a94`) |
| F24 | virtio-gpu: a response buffer too small for the payload gets no error header | fixed | #834 (`ea995a94`) |
| N1 | Worker failure panics the barrier caller | open | `hv/crates/vmlab-hv-devices/src/virtio/worker.rs:235` · W187 |
| N2 | Activation ignores failed saved queue conversion | open | `hv/crates/vmlab-hv-devices/src/virtio/block.rs:1092` · W188 |
| N3 | Cross-region descriptors fail single-slice access | open | `hv/crates/vmlab-hv-devices/src/virtio/net.rs:1680` · W189 |
| N4 | Queue enable after activation can diverge from device state | open | `hv/crates/vmlab-hv-devices/src/virtio/pci.rs:807` · W188 |
| N5 | Nonzero status writes can clear prior bits | open | `hv/crates/vmlab-hv-devices/src/virtio/pci.rs:603` · W188 |
| N6 | MSI-X disable may lose pending INTx | open | `hv/crates/vmlab-hv-devices/src/virtio/pci.rs:844` · W190 |
| N7 | Root configuration waits for device under global lock | open | `hv/crates/vmlab-hv-vmm/src/pci.rs:576` · W191 |
| N8 | Conflicting BAR assignment only affects guest configuration | not a fault | `hv/crates/vmlab-hv-devices/src/virtio/pci.rs:314` |
| N9 | Host link permissions vary with kernel version | open | `hv/crates/vmlab-hv-devices/src/virtio/fs/passthrough.rs:2010` · W192 |
| N10 | Sound pacing, status placement and snapshot timing need checks | open | `hv/crates/vmlab-hv-devices/src/virtio/sound/mod.rs:794` · W193 |
| N11 | Console staging can race reset | open | `hv/crates/vmlab-hv-devices/src/virtio/console.rs:657` · W194 |
| N12 | Receive errors can strand popped chains | open | `hv/crates/vmlab-hv-devices/src/virtio/net.rs:1009` · W189 |
| N13 | Blob unmap and destroyed context fence cleanup need GPU checks | open | `hv/crates/vmlab-hv-devices/src/virtio/gpu/renderer.rs:1827` · W195 |

## [virtio-devices-2.md](virtio-devices-2.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F1 | virtio-fs: `unlink` and `rmdir` are not recorded, so a create at the removed name re-points the removed inode | fixed | #893 (`835258a7`) |
| F2 | virtio-blk: `T_DISCARD` serves every range of a chain, with no limit, under the device lock | fixed | #896 (`15a6bb32`) |
| F3 | virtio-fs: a write-only handle is opened write-only on the host while the writeback cache is negotiated | fixed | #901 (`34d9e9ca`) |
| F4 | virtio-fs: a share stops answering after the guest has looked at 4096 files | fixed | #901 (`34d9e9ca`) |
| F5 | virtio-net: the transmit queue stalls when the switch connection drops while output is held back | fixed | #902 (`22977ea1`) |
| F6 | virtio-sound: a period larger than the host sink's ring loses audio | fixed | #902 (`22977ea1`) |
| F7 | virtio-fs: the umask of the host process is applied to every file and directory the guest creates | fixed | #901 (`34d9e9ca`) |
| F8 | virtio-pci: `FEATURES_OK` is still accepted after `DRIVER_OK` | fixed | #897 (`fa3e7878`) |
| F9 | virtio-pci: a one-byte write to the low byte of the MSI-X message control turns MSI-X off | fixed | #897 (`fa3e7878`) |
| F10 | Console, sound, virtio-fs and GPU interrupt a driver that turned interrupts off, and the console interrupts for nothing | fixed | #902 (`22977ea1`) |
| N1 | Invalid TAP header terminates receive processing | open | `hv/crates/vmlab-hv-devices/src/virtio/net/tap.rs:654` · W196 |
| N2 | Console kick queue has no bound | open | `hv/crates/vmlab-hv-devices/src/virtio/console.rs:961` · W197 |
| N3 | Descriptor count controls temporary lists | open | `hv/crates/vmlab-hv-devices/src/virtio/net/buffer.rs:26` · W198 |
| N4 | Feature reads can race reset | open | `hv/crates/vmlab-hv-devices/src/virtio/net.rs:429` · W196 |
| N5 | Pending MSI-X bits survive reset | open | `hv/crates/vmlab-hv-devices/src/virtio/pci.rs:543` · W190 |
| N6 | Nonzero status can still clear DRIVER_OK | open | `hv/crates/vmlab-hv-devices/src/virtio/pci.rs:603` · W188 |
| N7 | Restore trusts negotiated features and partially applies queues | open | `hv/crates/vmlab-hv-devices/src/virtio/pci.rs:1297` · W188 |
| N8 | INTx disable is stored but ignored on delivery | open | `hv/crates/vmlab-hv-devices/src/virtio/pci.rs:192` · W190 |
| N9 | Control coalescing can hide a disconnect | open | `hv/crates/vmlab-hv-devices/src/virtio/console.rs:130` · W197 |
| N10 | Filesystem work holds transport lock on kick thread | open | `hv/crates/vmlab-hv-devices/src/virtio/fs/device.rs:283` · W199 |
| N11 | Host open flags and inode numbers leak through translation | open | `hv/crates/vmlab-hv-devices/src/virtio/fs/passthrough.rs:1774` · W200 |
| N12 | Empty frames reach guest as header-only packets | open | `hv/crates/vmlab-hv-devices/src/virtio/net.rs:679` · W196 |
| N13 | Row transfers repeatedly traverse backing lists | open | `hv/crates/vmlab-hv-devices/src/virtio/gpu/mod.rs:1225` · W201 |
| N14 | Constructor limits vectors before queue assertion | not a fault | `hv/crates/vmlab-hv-devices/src/virtio/pci.rs:150` |

## [vmlab-disk.md](vmlab-disk.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F1 | A write to a preallocated zero cluster is lost | fixed | #542 |
| F2 | A build source with a host file as backing is read into the disk | fixed | #541 |
| F3 | Compressed clusters get a refcount range that is too long | fixed | #549 |
| F4 | A snapshot entry without extra data comes back with disk size 0 | fixed | #556 |
| F5 | Growing an image shows vmstate as disk data | fixed | #563 |
| F6 | Recovery refuses a QEMU snapshot table at the end of the file | fixed | #576 |
| F7 | A compressed cluster at the end of the file cannot be read | fixed | #562 |
| F8 | `convert -B` and `commit` fail on a size that is not a cluster multiple | fixed | #575 |
| F9 | Header counts have no upper limit | fixed | #555 |
| F10 | Two crafted header fields panic the process | fixed | #555 |
| F11 | `convert` onto its own source deletes the source | fixed | #543 |
| F11a | After source validation an interrupted convert can still leave a partial destination | open | `hv/crates/vmlab-disk/src/ops.rs:392` · W239 |
| N1 | L2 eviction could publish mappings before data was durable | fixed | `d6b93210d` |
| N2 | Discarded data is unspecified by the device contract | not a fault | `hv/crates/vmlab-disk/src/qcow2/mod.rs:1829` |
| N3 | Old snapshot table sizing assumes uniform extra fields | open | `hv/crates/vmlab-disk/src/qcow2/snapshot.rs:558` · W202 |
| N4 | Flush restarts free cluster scan | open | `hv/crates/vmlab-disk/src/qcow2/mod.rs:1206` · W203 |
| N5 | Concurrent writable opens lack file exclusion | open | `hv/crates/vmlab-disk/src/qcow2/mod.rs:324` · W204 |
| N6 | VM state alignment can overflow for extreme virtual sizes | open | `hv/crates/vmlab-disk/src/qcow2/mod.rs:681` · W205 |
| N7 | Empty end offset underflows L1 calculation | open | `hv/crates/vmlab-disk/src/qcow2/mod.rs:1699` · W205 |
| N8 | Format probe relies on four magic bytes | open | `hv/crates/vmlab-disk/src/qcow2/mod.rs:1974` · W206 |
| N9 | Applying snapshots retains excess state clusters | open | `hv/crates/vmlab-disk/src/qcow2/snapshot.rs:291` · W207 |
| N10 | L1 tail is cleared before snapshot apply completes | open | `hv/crates/vmlab-disk/src/qcow2/snapshot.rs:460` · W144 |
| N11 | Linked clones assume qcow2 backing | open | `hv/crates/vmlab-disk/src/ops.rs:91` · W206 |
| N12 | Recovery appends refcount tables on repeated opens | open | `hv/crates/vmlab-disk/src/qcow2/recovery.rs:64` · W208 |

## [vmlab-disk-2.md](vmlab-disk-2.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F12 | A backing chain of more than 9 files is refused | fixed | #1057 (`d93fa6ce`) |
| F13 | Recovery refuses a compressed cluster that ends the file | fixed | #1058 (`a11b0c25`) |
| F14 | `convert` deletes the destination before the source opens | fixed | #1055 (`f9ab395e`) |
| F15 | `resize` to 2 EiB or more does not grow the L1 table | fixed | #1056 (`f29c35f1`) |
| F16 | `create` writes a backing name that no open accepts | fixed | #1057 (`d93fa6ce`) |
| F17 | A safe rebase resolves a relative backing path in two ways | fixed | #1057 (`d93fa6ce`) |
| F18 | A size that is not a multiple of 512 loses the end of the disk | fixed | #1056 (`f29c35f1`) |
| F19 | An online snapshot of a version 2 image writes zero-flag entries | fixed | #1059 (`25799220`) |
| F20 | Applying a snapshot with a shorter L1 leaks the longer table | fixed | #1059 (`25799220`) |
| F21 | A failed `create` leaves a file that `up` takes as the disk | fixed | #1058 (`a11b0c25`) |
| N13 | Version 2 growth reproduced on writable reopen | open | `hv/crates/vmlab-disk/src/qcow2/recovery.rs:64` · W208 |
| N14 | Verify retries after a sync failure with tables already marked clean | open | `hv/crates/vmlab-disk/src/qcow2/mod.rs:1147` · W209 |
| N15 | Zero clusters expand into allocated data | open | `hv/crates/vmlab-disk/src/ops.rs:460` · W210 |
| N16 | Snapshot rewrite normalizes untouched entries | open | `hv/crates/vmlab-disk/src/qcow2/snapshot.rs:130` · W211 |
| N17 | Duplicate snapshot names are ambiguous | open | `hv/crates/vmlab-disk/src/qcow2/snapshot.rs:162` · W211 |
| N18 | Refcount table extension lacks a growth limit | open | `hv/crates/vmlab-disk/src/qcow2/refcount.rs:165` · W212 |
| N19 | Old snapshots without sizes can expose stale state after grow | open | `hv/crates/vmlab-disk/src/qcow2/mod.rs:1602` · W213 |
| N20 | Grow after rebase can reveal a stale cluster tail | open | `hv/crates/vmlab-disk/src/qcow2/mod.rs:1625` · W213 |
| N21 | Poisoning after partial mutation preserves recoverability | not a fault | `hv/crates/vmlab-disk/src/qcow2/snapshot.rs:79` |
| N22 | Info probes backing bytes despite recorded format | open | `hv/crates/vmlab-disk/src/ops.rs:207` · W206 |

## [vmm-core.md](vmm-core.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F1 | A crafted snapshot makes the restore allocate without limit | fixed | #612 (`4d010783`) |
| F2 | Floppy: a restored command whose operation does not match its opcode panics the host | fixed | #612 (`4d010783`) |
| F3 | Cirrus: a restored waiting BitBLT has unchecked geometry | fixed | #640 (`7a227be0`) |
| F4 | ISA DMA (and every device on `ram.mem`) writes SMRAM and write-protected shadow RAM | fixed | #611 (`eedbbb1a`), #1620 |
| F5 | Non-secure q35 and pc: the SMRAM lock (D_LCK) is not enforced | fixed | #611 (`eedbbb1a`) |
| F6 | Floppy: READ ID after an out-of-range sector adds 1 to 255 | fixed | #793 (`883a802f`) |
| F7 | PIIX4 PM window: 128 ports over a 64-aligned base, and a subtraction that wraps at 0xffff | fixed | #641 (`a4e76a68`) |
| F8 | pc: a VGA framebuffer BAR placed over low RAM ends the VM | fixed | #791 (`733d0deb`) |
| F9 | A guest reset that is pending when a snapshot load starts runs after the load | fixed | #790 (`38397089`) |
| F10 | The direct-kernel ACPI PM block is not in snapshots | fixed | #794 (`b5eb0308`), #1620 |
| F11 | I/O BARs placed below 0x1000 are never dispatched | fixed | #867 (`b91a09e0`) |
| F12 | q35: an expansion ROM or BAR placed over chipset MMIO takes the access | fixed | #792 (`48a196f5`) |
| F13 | fw_cfg SMI negotiation keeps a stale DMA high address | fixed | #867 (`b91a09e0`) |
| F14 | A four-byte write at 0xcfd-0xcff spills into the next register, and past offset 255 | fixed | #867 (`b91a09e0`) |
| F15 | The high dword of a 64-bit BAR is not aligned to the BAR size | fixed | #1610 (`405e13e16`) |
| F16 | pc: every SMBus port write turns the controller back on | fixed | #1610 (`405e13e16`) |
| F17 | RTC reset clears the SET bit | fixed | #1610 (`405e13e16`) |
| F18 | Port-I/O BAR service holds the PCI root lock across the device call | fixed | #1610 (`405e13e16`) |
| N-PM | PM byte writes clobbered adjacent lanes | fixed | `c2cbf3080` |
| N-PMBASE | Guest-selected PM window can shadow its own ports | not a fault | `hv/crates/vmlab-hv-vmm/src/chipset.rs:627` |
| N-WRAP | Boundary-spanning port accesses wrapped | fixed | `c2cbf3080` |
| N-DMA | DMA wrapping and decrement deliberately match the QEMU oracle | not a fault | `hv/crates/vmlab-hv-devices/src/chipset/isa.rs:283` |
| N-VGA | VGA review found no unguarded VRAM access | not a fault | `docs/reviews/vmm-core.md:593` |
| N-IRQ | Shared interrupt sources were lost across restore | fixed | `c2cbf3080` |
| N-SLOTS | Direct mappings may collide with high RAM | open | `hv/crates/vmlab-hv-vmm/src/vfio.rs:492` · W214 |
| N-TSEG | Programmable TSEG size can differ from fixed slot | open | `hv/crates/vmlab-hv-vmm/src/smm.rs:116` · W215 |
| N-CPUID | Restoring CPUID after first run depends on KVM behavior | open | `hv/crates/vmlab-hv-vmm/src/snapshot.rs:1424` · W216 |
| N-SMRAM-RESTORE | Saved open flags restore separately from SMRAM lock | open | `hv/crates/vmlab-hv-vmm/src/smm.rs:330` · W215 |
| N-PC-RESTORE | PC restore updates A20 before validating SMI | open | `hv/crates/vmlab-hv-vmm/src/chipset.rs:236` · W217 |
| N-PIT | PIT updates raced guest programming | fixed | `c2cbf3080` |
| N-FLOPPY-N | Floppy ignores nonstandard sector lengths | open | `hv/crates/vmlab-hv-devices/src/floppy/mod.rs:34` · W218 |
| N-HPET | HPET does not enforce advertised routes | open | `hv/crates/vmlab-hv-devices/src/chipset/hpet.rs:109` · W219 |
| N-A20 | Last writer controls A20 as intended | not a fault | `hv/crates/vmlab-hv-vmm/src/builder.rs:1067` |
| N-SERIAL | Serial log grew without bound | fixed | `2aa410e54` |

## [vmm-core-2.md](vmm-core-2.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F1 | A macOS-policy guest grows the logged MSR set and the machine log without limit | fixed | #941 (`4875fd91`) |
| F2 | The F12 fix puts every q35 PCI MMIO access behind the chipset MMIO bus lock, which a TPM command holds | fixed | #942 (`5993a202`) |
| F3 | Device writes to a write-protected PAM bank are read back by devices | fixed | #942 (`5993a202`) |
| N-FIXES | First-pass recheck found no incomplete original fix | not a fault | `docs/reviews/vmm-core-2.md:222` |
| N-F1-ALLOWANCE | Section allowance lacks a test against largest device | open | `hv/crates/vmlab-hv-vmm/src/snapshot.rs:897` · W220 |
| N-PAM-WO | Write-only PAM device reads need hardware comparison | open | `hv/crates/vmlab-hv-vmm/src/q35.rs:60` · W221 |
| N-MSR-MERGE | Saved MSR logging history merges with live set | open | `hv/crates/vmlab-hv-vmm/src/snapshot.rs:1362` · W140 |
| N-LOWPORT | Delay ports scanned PCI functions | fixed | #1622 |
| N-IOBUS | Port dispatch held bus lock across callbacks | fixed | #1622 |
| N-SMBBA | Guest programmed overlapping SMBus and DMA ports | not a fault | `hv/crates/vmlab-hv-vmm/src/chipset.rs:486` |
| N-HPET-PULSE | Mixing edge and level routes is guest misconfiguration | not a fault | `hv/crates/vmlab-hv-devices/src/chipset/hpet.rs:95` |
| N-VHOST-USER | Fileless PAM range is absent from backend table | open | `hv/crates/vmlab-hv-devices/src/virtio/fs/vhost_user.rs:330` · W222 |

## [win3d-driver.md](win3d-driver.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F1 | The capset escape writes to an address the user gives, without a probe | fixed | #751 (`5126a560`) |
| F2 | The installer's state directory can be owned or written by a standard user, and a SYSTEM task runs a script from it | fixed | #753 (`8fafc0f4`) |
| F3 | The capset id of the escape is not bounded before it indexes an array | fixed | #751 (`5126a560`) |
| F4 | The submit escape adds a user length in 32 bits and then copies that length | fixed | #752 (`ec5ea9c4`) |
| F5 | The scanout count of the host is used as a loop bound over arrays of one and sixteen | fixed | #754 (`a9fbc0cd`) |
| F6 | The capset size of the host wraps the response size, and the escape then copies the unwrapped size | fixed | #751 (`5126a560`) |
| F7 | Any process can point the scanout at any resource | fixed | #755 (`a48f0eac`) |
| F8 | A present that a user can make fail is mapped in Patch, where a failure is a bugcheck | fixed | #756 (`53b92a70`) |
| F9 | The pipe of the two helpers reads more bytes than its buffer has | fixed | #757 (`8c037645`) |
| F10 | A failed allocation in CreateAllocation is dereferenced | fixed | #757 (`8c037645`) |
| N1 | Test signing is the explicit package policy | not a fault | `guest/win3d/installer/vmlab-win3d.ps1:750` |
| N2 | Verify resolution helper token privileges in Session.cpp 134–165 | open | `guest/win3d/build/kmd/PINS:7` · W223 |
| N3 | Console child uses SYSTEM on interactive desktop | open | `guest/vdisplay-windows/install.cpp:108` · W223 |
| N4 | Verify allocation and control waits in viogpu_allocation.cpp 1079 and viogpu_queue.cpp 167 | open | `guest/win3d/build/kmd/PINS:7` · W224 |
| N5 | Verify allocation failure bugcheck in viogpu_command.cpp 1085 | open | `guest/win3d/build/kmd/PINS:7` · W224 |
| N6 | Diagnostic escape visibility lacks caller restrictions | open | `guest/win3d/patches/kmd/kmd-recover-from-timeouts.patch:656` · W225 |
| N7 | Verify trace-only stall controls stay out of packages | open | `guest/win3d/patches/kmd/kmd-flip-trace-build.patch:60` · W225 |
| N8 | Late cursor completion can signal a newer upload | open | `guest/win3d/patches/kmd/kmd-hardware-pointer.patch:346` · W226 |
| N9 | Pointer and frame writes occupy disjoint areas | not a fault | `guest/vdisplay-windows/driver.cpp:366` |
| N10 | Shared layout is copied and mutable index rechecked | not a fault | `guest/vdisplay-windows/protocol.h:87` |
| N11 | Kernel build lacks static analysis | open | `guest/win3d/build/kmd/README.md:280` · W227 |

## [wscript.md](wscript.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F1 | A script forward follows the guest's claim, not the lease | fixed | #665 (`1aa68aaa`) |
| F2 | Dropping a deep value overflows the native stack and aborts the daemon | fixed | #666 (`695049e2`) |
| F3 | A provision cancelled inside `m.restore()` leaves the workspace syncer stopped | fixed | #802 (`2813586c`) |
| F4 | A first-boot script outlives its timeout | fixed | #803 (`5bfaa65f`) |
| F5 | A script that does not call the host cannot be stopped | fixed | #671 (`5978ab78`) |
| F6 | A terminal's buffer has no limit and `expect` is quadratic | fixed | #667 (`3a8bb33b`) |
| F7 | A very large timeout panics the script thread, or sleeps for ever | fixed | #804 (`84bb1eed`) |
| F8 | `Term.expect` destroys a character split across two reads | fixed | #861 (`26834845`) |
| F9 | `vmlab validate` accepts a script with no entry point | fixed | #861 (`26834845`) |
| F10 | `print` and `println` go to the daemon's log file | fixed | #861 (`26834845`) |
| F11 | A recursion fault prints 10,000 function names | fixed | #861 (`26834845`) |
| F12 | A region number above `u32::MAX` wraps | fixed | #861 (`26834845`) |
| N1 | Scripts are trusted as host programs | not a fault | `docs/reviews/wscript.md:450` |
| N2 | Pull follows destination links in shared trees | open | `src/labd/vm_agent.rs:1387` · W069 |
| N3 | Event handler concurrency lacks a bound | open | `src/labd/mod.rs:215` · W228 |
| N4 | Script logging passes guest text unchanged | open | `src/scripting/mod.rs:683` · W068 |
| N5 | Forward returns ID without selected port | open | `src/scripting/runner.rs:506` · W229 |
| N6 | Console tail read the entire log and required UTF-8 | fixed | `2aa410e54` |
| N7 | Duration resolution rejects nonfinite values | not a fault | `src/record/mod.rs:238` |
| N8 | Image polling decodes the reference repeatedly | open | `src/scripting/mod.rs:568` · W230 |
| N9 | Stop and close can block cancellation | open | `src/scripting/terminal.rs:177` · W231 |
| N10 | Cancelled term state is discarded after unwind | not a fault | `src/scripting/terminal.rs:121` |

## [wscript-2.md](wscript-2.md)

| Code | Finding | State | Evidence |
| --- | --- | --- | --- |
| F13 | The instruction budget does not limit memory | fixed | #1086 (`2acd4ec9`) |
| F14 | A `Machine` handle keeps the instance it was made from | fixed | #1087 (`c2100893`) |
| F15 | A cancelled script runs on through every host call that does not wait | fixed | #1087 (`c2100893`) |
| F16 | `vmlab script --record` leaves a recording running when a later one fails to start | fixed | #1088 (`5ade432e`) |
| F17 | The instruction budget ends a correct script | fixed | #1086 (`2acd4ec9`) |
| F18 | `Term.read` destroys a character split across two reads | fixed | #1089 (`ee3f0e6e`) |
| F19 | The entry point is checked by `vmlab validate` only | fixed | #1089 (`ee3f0e6e`) |
| F20 | `m.snapshots()` lists an interrupted capture | fixed | #1088 (`5ade432e`) |
| N11 | Terminal send can wait indefinitely for credit | open | `src/labd/vm_agent.rs:1857` · W232 |
| N12 | Pointer coordinates live on individual handles | open | `src/scripting/mod.rs:97` · W233 |
| N13 | Paced typing accepts unbounded delays | open | `src/scripting/mod.rs:1087` · W233 |
| N14 | Short waits can expire during first OCR pass | open | `src/scripting/mod.rs:1505` · W234 |
| N15 | Zero-time expectation skips new output | open | `src/scripting/terminal.rs:148` · W232 |
| N16 | Lossy matching can consume partial UTF-8 | open | `src/scripting/terminal.rs:128` · W232 |
| N17 | Cancellation during restart can leave machine stopped | open | `src/labd/lab.rs:2281` · W235 |
| N18 | Unbounded handlers can lag and lose events | open | `src/labd/mod.rs:208` · W228 |
| N19 | Partial prints generate individual log records | open | `src/labd/mod.rs:228` · W228 |
| N20 | ICMP rule accepts a meaningless port | open | `src/scripting/runner.rs:403` · W236 |
| N21 | Deferred drop queue requires a panicking destructor to retain values | not a fault | `vendor/wscript-core/src/value.rs:149` |

## Open work

Each row is one proposed assignment. S means a local change or check, M spans a subsystem, and L requires coordinated changes or extensive validation. The helios column estimates the minimum integration environment beyond ordinary checks. A lab may include multiple machines. USB return tests need a physical device and GPU tests need suitable hardware.

| ID | Work | Review and codes | Size | Helios |
| --- | --- | --- | --- | --- |
| W001 | Desktop client isolation | `appshare-media` N2 | M | neither |
| W002 | Bound app connections and setup time | `appshare-media` N3, N4 | M | neither |
| W003 | App launch diagnostics and display parsing | `appshare-media` N5, N17 | S | VM |
| W004 | Session socket permissions | `appshare-media` N8 · `guest-agents-2` N9 | S | neither |
| W005 | Media cache retention and modes | `appshare-media` N9, N16 | M | neither |
| W006 | Media tree traversal | `appshare-media` N11, N12 | M | neither |
| W007 | Image format preflight | `appshare-media` N13, N14, N15 | M | neither |
| W008 | Define WCL import detection and scope | `config` N1, N2 | M | neither |
| W009 | Trunk PSK policy and validation | `config` N5 · `networking` N1 | M | neither |
| W010 | Template login validation and secret handling | `config` N6, N7, N15 · `template-build` N4 | M | neither |
| W011 | Check imported hardware limits and local resolver errors | `config` N8, N13, N14 · `config-2` N24 · `templates-registry` N12 | M | neither |
| W012 | Validate network declarations against segments | `config` N9, N10, N11, N12 · `config-2` N23 | M | neither |
| W013 | Validate host GPU addresses | `config` N16 | S | neither |
| W014 | Host configuration reload consistency | `config` N17 | M | lab |
| W015 | Validate store lookup and removal components | `config` N19 · `config-2` N29 | M | neither |
| W016 | Host file and trust list diagnostics | `config-2` N21, N27, N28 | S | neither |
| W017 | Container target and environment uniqueness | `config-2` N22 | S | neither |
| W018 | Unify guest family selection | `config-2` N25, N26 | M | neither |
| W019 | Redact rejected URLs | `config-2` N30 | S | neither |
| W020 | Healthcheck process accounting | `containers` N3, N7 | M | VM |
| W021 | Resolve login paths within the rootfs | `containers` N5 | S | neither |
| W022 | Publish scratch disks and digest records atomically | `containers` N8 · `containers-2` M4 | S | neither |
| W023 | Coordinate per-run monitor lifetimes | `containers-2` M1 | M | VM |
| W024 | Reset health on restore | `containers-2` M3 | M | VM |
| W025 | Image user group resolution | `containers-2` M5 | M | neither |
| W026 | DHCP resolver settings | `containers-2` M8 | S | VM |
| W027 | Stop during setup and idle exec | `containers-2` M9, M11 | M | VM |
| W028 | Transport-aware volume validation | `containers-2` M10 | M | neither |
| W029 | Conflict visibility and resolution scope | `dev-machines` N1, N2, N8 · `labd-sync-2` N16 | M | neither |
| W030 | Serialize restore with edits and reload | `dev-machines` N3, N4 | M | lab |
| W031 | Host permission policy on pull | `dev-machines` N5 · `labd-sync-2` N14 | S | neither |
| W032 | Ledger lifecycle across destroy and root changes | `dev-machines` N6, N7 | M | neither |
| W033 | Reject special diff inputs | `dev-machines` N9 · `labd-sync-2` N20 | S | neither |
| W034 | External workspace policy | `dev-machines` N10 | M | neither |
| W035 | Clipboard consent and synchronization | `display` N1, N2 | M | VM |
| W036 | Viewer render limits and queue pressure | `display` N3, N15 | L | VM |
| W037 | Delay CPU registration | `display` N5 | S | neither |
| W038 | Display invalidation and retry pacing | `display` N6, N7 | M | neither |
| W039 | Bound display peers and validate pixel descriptors | `display` N8, N9, N10 · `display-2` N16 | M | neither |
| W040 | Input reconnect and event handling | `display` N11, N12 | M | neither |
| W041 | Recorder rectangle offsets | `display` N13 | S | neither |
| W042 | Report unsupported keysyms | `display` N14 | S | neither |
| W043 | CPU copy sequencing | `display-2` N17 | S | neither |
| W044 | Reduce capture and PNG work | `display-2` N18, N19, N20 | M | VM |
| W045 | Pointer and key delivery | `display-2` N21, N22, N30 | M | neither |
| W046 | Viewer input and host compatibility | `display-2` N23, N28 | M | VM |
| W047 | Viewer process and address arguments | `display-2` N24, N25, N26 | S | neither |
| W048 | Persist frame import fallback | `display-2` N29 | M | VM |
| W049 | Arm variable store updates | `firmware` N3 | M | VM |
| W050 | Verify archives before caching | `firmware` N5 | S | neither |
| W051 | Bound fw_cfg processing and serialization | `firmware` N6, N9 | M | neither |
| W052 | Stable per-machine SMBIOS identity | `firmware` N10 | M | neither |
| W053 | Crash-safe variable restore | `firmware` N11 | M | neither |
| W054 | Update firmware guide | `firmware` N15 | S | neither |
| W055 | FUSE coverage | `fuzz-coverage` N1 | M | neither |
| W056 | Storage model coverage | `fuzz-coverage` N2 | L | neither |
| W057 | Record decoder coverage | `fuzz-coverage` N3 | S | neither |
| W058 | Snapshot decoding coverage | `fuzz-coverage` N4 | L | neither |
| W059 | Archive coverage | `fuzz-coverage` N5 | M | neither |
| W060 | Display coverage | `fuzz-coverage` N6 | M | neither |
| W061 | Cover X11, virtual TCP and legacy protocol parsing | `fuzz-coverage` N7, O2 | L | neither |
| W062 | Bound boot control lines | `fuzz-coverage` O1 | S | neither |
| W063 | Record decoding and memory use | `guest-agents` N1, N2 | M | neither |
| W064 | Unix login arguments, identity and working directory | `guest-agents` N3, N4 · `guest-agents-2` N3, N4 | M | VM |
| W065 | Terminal socket privacy | `guest-agents` N6 | S | neither |
| W066 | Report iterator errors | `guest-agents` N7 · `guest-agents-2` N8 | S | neither |
| W067 | Legacy parser limits and DOS stack | `guest-agents` N8, N9, N10 · `legacy-agents` N2 | M | VM |
| W068 | Guest text in script and terminal output | `guest-agents` N13 · `wscript` N4 | M | neither |
| W069 | Pull link handling and space reserve | `guest-agents-2` N1, N2 · `wscript` N2 | M | neither |
| W070 | Metadata-only updates | `guest-agents-2` N5 | S | neither |
| W071 | Handle late protocol mismatch | `guest-agents-2` N6 | M | VM |
| W072 | Windows reboot identity | `guest-agents-2` N7 | M | VM |
| W073 | Installer signature compatibility | `install-release` N2, N3 | M | neither |
| W074 | Explicit executable mode | `install-release` N6 | S | neither |
| W075 | Report prerelease API failures | `install-release` N7 | S | neither |
| W076 | Release tag preflight | `install-release` N8 | S | neither |
| W077 | Verify publication inputs and errors | `install-release-2` N12, N13, N19 | M | neither |
| W078 | Consistent installation across interruptions | `install-release-2` N14, N15, N18 | M | neither |
| W079 | Fetch destinations and staging cleanup | `install-release-2` N16, N17 | S | neither |
| W080 | Release metadata and environment | `install-release-2` N21, N22 | S | neither |
| W081 | Durable state writes and persistence errors | `lab-lifecycle` N1 · `lab-lifecycle-2` N15 | M | neither |
| W082 | Shutdown signal handling | `lab-lifecycle` N2, N3 | M | lab |
| W083 | Startup failure accounting | `lab-lifecycle` N4, N5, N6 | M | neither |
| W084 | Supervisor liveness diagnosis | `lab-lifecycle` N7 · `lab-lifecycle-2` N9 | S | neither |
| W085 | Offline runtime directory cleanup | `lab-lifecycle` N8 | M | neither |
| W086 | Nonblocking socket acquisition | `lab-lifecycle-2` N11 | S | neither |
| W087 | Align startup side effects with admission | `lab-lifecycle-2` N12, N13, N16 | M | lab |
| W088 | Close task registration at shutdown | `lab-lifecycle-2` N14 | M | neither |
| W089 | Define trusted workspace content policy | `labd-sync` N1, N2 | M | neither |
| W090 | Preserve concurrent destination edits | `labd-sync` N3 | M | neither |
| W091 | Scan cache accuracy and cost | `labd-sync` N5, N12 | M | neither |
| W092 | Durable ledger writes | `labd-sync` N6 | S | neither |
| W093 | Windows name preflight | `labd-sync` N7 | M | VM |
| W094 | Guest mount watch recovery | `labd-sync` N8 | M | VM |
| W095 | Oversize resolution | `labd-sync` N9 | M | neither |
| W096 | Scan and digest symlink handling | `labd-sync` N11 · `labd-sync-2` N22 | M | neither |
| W097 | Prune prefix semantics | `labd-sync-2` N15 | M | neither |
| W098 | Walk debounce and placement ordering | `labd-sync-2` N17, N18 | M | neither |
| W099 | Back off persistent lock checks | `labd-sync-2` N19 | S | neither |
| W100 | Re-seed size limits | `labd-sync-2` N21 | M | neither |
| W101 | Legacy serial readiness | `legacy-agents` N1, N10 | M | VM |
| W102 | DOS installation and exit diagnostics | `legacy-agents` N3, N7, N18 | M | VM |
| W103 | Win32 agent service and port lifecycle | `legacy-agents` N4, N5, N8, N9 | L | VM |
| W104 | Legacy shutdown semantics | `legacy-agents` N6, N15 | M | VM |
| W105 | TempleOS JSON compatibility | `legacy-agents` N11, N16 | M | VM |
| W106 | Legacy documentation corrections | `legacy-agents` N12, N19 | S | neither |
| W107 | Agent socket privacy | `legacy-agents` N13 | M | neither |
| W108 | Win32 process cleanup | `legacy-agents` N17 | M | VM |
| W109 | Worktree destination filtering | `networking` N2, N3 | M | lab |
| W110 | Fast-path map lifetime | `networking` N5 | M | lab |
| W111 | Retry transient accepts | `networking` N6 | S | neither |
| W112 | Lease and reservation consistency | `networking` N7, N10 | M | lab |
| W113 | UDP remote isolation | `networking` N8 | M | neither |
| W114 | IPv4 checksum validation | `networking` N9 | S | neither |
| W115 | Tap setup and host traffic policy | `networking-2` N11, N12 | M | lab |
| W116 | Bound peer segment lifetimes | `networking-2` N13 | M | neither |
| W117 | Routing admission and ARP fairness | `networking-2` N14, N15 | M | neither |
| W118 | Virtual TCP edge cases | `networking-2` N16, N17 | M | neither |
| W119 | Authoritative local DNS misses | `networking-2` N18 | S | neither |
| W120 | Output path and container integrity | `record-vision` N1, N7 | M | neither |
| W121 | Reduce recorder memory and worker stalls | `record-vision` N2, N3 | M | neither |
| W122 | Recorder lifecycle and events | `record-vision` N5, N6 | M | neither |
| W123 | Recording byte limit | `record-vision` N8 | S | neither |
| W124 | OCR preflight and diagnostics | `record-vision` N9, N14 | S | neither |
| W125 | Match and click consistency | `record-vision` N11 | M | VM |
| W126 | Overlay geometry | `record-vision` N12, N13 | M | neither |
| W127 | Host edit and metadata semantics | `smb` N1, N9 | M | lab |
| W128 | Port and runtime directory lifecycle | `smb` N2, N8 | M | neither |
| W129 | Resolve Unix user by identity | `smb` N4 | S | neither |
| W130 | Share path and name compatibility | `smb` N5, N10 | M | VM |
| W131 | Legacy authentication policy | `smb` N6 | S | VM |
| W132 | Guest mount credential lifetime | `smb` N7 | M | VM |
| W133 | SMB3 extension policy | `smb-2` N12 | M | lab |
| W134 | Per-machine route isolation | `smb-2` N13 | M | lab |
| W135 | XP mount targets | `smb-2` N14 | M | VM |
| W136 | Reload diagnostics | `smb-2` N15 | M | neither |
| W137 | Verify ready listener ownership | `smb-2` N16 · `smb` F8 | M | lab |
| W138 | SMB1 account policy | `smb-2` N17 | M | VM |
| W139 | Clean credential staging files | `smb-2` N18 | S | neither |
| W140 | Restore MSR history exactly | `snapshots` N1 · `vmm-core-2` N-MSR-MERGE | M | VM |
| W141 | Validate and stream state before switching | `snapshots` N2, N3 | L | neither |
| W142 | Quiescent startup for online restore | `snapshots` N4 · `snapshots-2` N17 | L | VM |
| W143 | Extended CPU state coverage | `snapshots` N7 | L | VM |
| W144 | Crash-safe L1 replacement | `snapshots` N9 · `vmlab-disk` N10 | M | neither |
| W145 | Delete lock scope and exclusion | `snapshots-2` N11, N12 | M | neither |
| W146 | Distinguish resync from load failure | `snapshots-2` N14 | M | VM |
| W147 | Coordinate lab resume | `snapshots-2` N15 | L | lab |
| W148 | Measure trace recording and cache churn | `tcg` N1, N4, N5 | M | neither |
| W149 | Define CPU failure state | `tcg` N2 | M | neither |
| W150 | Validate Sail parser limits | `tcg` N8 | S | neither |
| W151 | Definition asset scope | `template-build` N1 · `templates-registry` N11 | M | neither |
| W152 | Template authenticity policy | `template-build` N2 | L | neither |
| W153 | Build secret retention | `template-build` N5, N6 | M | neither |
| W154 | Bound and cancel build I/O | `template-build` N7, N8 | M | neither |
| W155 | Variant build identity and reservations | `template-build` N9, N10 | M | neither |
| W156 | Artifact expansion budget | `template-build` N11 | S | neither |
| W157 | Missing agent stamp diagnostics | `template-build` N12 | S | neither |
| W158 | Durable installation | `templates-registry` N1 | M | neither |
| W159 | Manifest integrity and uniqueness | `templates-registry` N2, N14 | M | neither |
| W160 | Checked transfer accounting | `templates-registry` N3 | S | neither |
| W161 | Metadata round trip and loader restrictions | `templates-registry` N4, N5 | M | neither |
| W162 | Bound archive extraction | `templates-registry` N6 | M | neither |
| W163 | Serialize clone checks with removal | `templates-registry` N7 | L | neither |
| W164 | Concurrent index publication | `templates-registry` N8 | M | neither |
| W165 | Stream registry blob transfers | `templates-registry` N9 · `templates-registry-2` N23 | M | neither |
| W166 | Registry reference grammar | `templates-registry` N10 | S | neither |
| W167 | Lock registry list updates | `templates-registry` N13 | S | neither |
| W168 | Classify authentication failures | `templates-registry` N15, N16 | M | neither |
| W169 | Serialize Docker config updates | `templates-registry-2` N17 | S | neither |
| W170 | Verify layer and base identity | `templates-registry-2` N18, N24 | M | neither |
| W171 | Consistent registry pin selection | `templates-registry-2` N19 | M | neither |
| W172 | Scope challenge handling to origin | `templates-registry-2` N20, N21 | M | neither |
| W173 | Catalog request budget | `templates-registry-2` N22 | M | neither |
| W174 | Reserve physical device identity | `usb` N1, N2 | M | lab |
| W175 | USB operation serialization | `usb` N3, N4 | M | neither |
| W176 | Claim and restore interface state | `usb` N5, N6, N7 | M | VM |
| W177 | Transfer accounting and completion retention | `usb` N8, N9 | M | neither |
| W178 | USB capability diagnostics | `usb` N10 | S | neither |
| W179 | Update USB module comments | `usb` N11 | S | neither |
| W180 | Physical USB return on exit | `usb-2` N12 | M | VM |
| W181 | xHCI endpoint and reset semantics | `usb-2` N13, N21, N22 | M | neither |
| W182 | Control event delivery and command latency | `usb-2` N14, N19 | M | VM |
| W183 | Map completion status | `usb-2` N15 | M | neither |
| W184 | USB polling cost and throughput | `usb-2` N16, N20 | M | VM |
| W185 | Configuration claim rollback | `usb-2` N17, N18 | M | VM |
| W186 | UHCI byte writes | `usb-2` N23 | S | neither |
| W187 | Queue worker error propagation | `virtio-devices` N1 | M | neither |
| W188 | Validate transport and queue state on activation and restore | `virtio-devices` N2, N4, N5 · `virtio-devices-2` N6, N7 | M | neither |
| W189 | Descriptor boundaries and completion | `virtio-devices` N3, N12 | M | neither |
| W190 | Interrupt mode switches | `virtio-devices` N6 · `virtio-devices-2` N5, N8 | M | neither |
| W191 | PCI root lock scope | `virtio-devices` N7 | M | neither |
| W192 | Filesystem link compatibility | `virtio-devices` N9 | M | neither |
| W193 | Audio queues and quiescence | `virtio-devices` N10 | L | VM |
| W194 | Console reset ordering | `virtio-devices` N11 | M | neither |
| W195 | GPU cleanup and fences | `virtio-devices` N13 | L | VM |
| W196 | Network receive and reset validation | `virtio-devices-2` N1, N4, N12 | M | neither |
| W197 | Console notification queues | `virtio-devices-2` N2, N9 | M | neither |
| W198 | Descriptor allocation limits | `virtio-devices-2` N3 | S | neither |
| W199 | Separate filesystem work from transport lock | `virtio-devices-2` N10 | L | neither |
| W200 | Filesystem flag and inode translation | `virtio-devices-2` N11 | M | neither |
| W201 | GPU transfer iteration | `virtio-devices-2` N13 | M | neither |
| W202 | Use actual snapshot table lengths | `vmlab-disk` N3 | M | neither |
| W203 | Allocation scan efficiency | `vmlab-disk` N4 | S | neither |
| W204 | Writable image exclusion | `vmlab-disk` N5 | M | neither |
| W205 | Virtual size arithmetic | `vmlab-disk` N6, N7 | M | neither |
| W206 | Backing format propagation | `vmlab-disk` N8, N11 · `vmlab-disk-2` N22 | M | neither |
| W207 | Release stale VM state | `vmlab-disk` N9 | M | neither |
| W208 | Recovery space reuse | `vmlab-disk` N12 · `vmlab-disk-2` N13 | M | neither |
| W209 | Flush failure durability | `vmlab-disk-2` N14 | M | neither |
| W210 | Sparse zero cluster preservation | `vmlab-disk-2` N15 | M | neither |
| W211 | Foreign snapshot compatibility | `vmlab-disk-2` N16, N17 | M | neither |
| W212 | Cap refcount allocation | `vmlab-disk-2` N18 | M | neither |
| W213 | Clear newly visible disk areas | `vmlab-disk-2` N19, N20 | M | neither |
| W214 | Check direct mapping collisions | `vmm-core` N-SLOTS | M | VM |
| W215 | SMRAM geometry and restore consistency | `vmm-core` N-TSEG, N-SMRAM-RESTORE | M | VM |
| W216 | Reset across host kernels | `vmm-core` N-CPUID | M | VM |
| W217 | Validate chipset state before applying | `vmm-core` N-PC-RESTORE | S | neither |
| W218 | Floppy sector handling | `vmm-core` N-FLOPPY-N | M | neither |
| W219 | Enforce timer route mask | `vmm-core` N-HPET | S | neither |
| W220 | Test snapshot section allowance | `vmm-core-2` N-F1-ALLOWANCE | S | neither |
| W221 | Verify PAM read semantics | `vmm-core-2` N-PAM-WO | M | neither |
| W222 | Backend low-memory coverage | `vmm-core-2` N-VHOST-USER | M | VM |
| W223 | Windows helper identity | `win3d-driver` N2, N3 | M | VM |
| W224 | Kernel wait and allocation handling | `win3d-driver` N4, N5 | L | VM |
| W225 | Diagnostic access and packaging | `win3d-driver` N6, N7 | M | neither |
| W226 | Cursor completion identity | `win3d-driver` N8 | M | VM |
| W227 | Driver build analysis | `win3d-driver` N11 | M | neither |
| W228 | Handler concurrency, lag and logging | `wscript` N3 · `wscript-2` N18, N19 | M | neither |
| W229 | Report assigned forward port | `wscript` N5 | S | neither |
| W230 | Cache wait reference images | `wscript` N8 | S | neither |
| W231 | Cancellation during close | `wscript` N9 | M | neither |
| W232 | Terminal deadlines and decoding | `wscript-2` N11, N15, N16 | M | neither |
| W233 | Script input state and delay checks | `wscript-2` N12, N13 | M | neither |
| W234 | OCR deadline semantics | `wscript-2` N14 | S | neither |
| W235 | Restart cancellation contract | `wscript-2` N17 | M | VM |
| W236 | Reject port for ICMP | `wscript-2` N20 | S | neither |
| W237 | Preserve ledger protections when host workspace is absent | `dev-machines` F2a, F2b, F2c, F5a | M | lab |
| W238 | Require signing for mixed SMB dialects | `smb` F4a | M | VM |
| W239 | Publish converted images atomically | `vmlab-disk` F11a | S | neither |
