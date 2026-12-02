---
slug: phase-asahi-z15
kind: verification
created: 2026-12-02
card: 1510
---

# Z15 of phase asahi: vmlab declares, describes and reaches an Apple M1 machine

The verification report of row Z15 of `DESIGN.md` (N27). The codes are
those of the design. Every number is *measured* on helios on 2026-12-02 at
the commits of the branch `card-1510`, unless it says otherwise.

## Sources read

- W2, m1n1 v1.9.9 (MIT): `src/payload.c` (`check_var`: a payload
  variable `chosen.<name>=<value>` becomes a string property of `/chosen`),
  `src/kboot.c` (`dt_set_chosen`, and which nodes `dt_disable_missing_devs`
  disables: `usb-drd`, `acio`, `i2c`, not the serial ports).
- W4, Linux 6.18 `arch/arm64/boot/dts/apple/t8103.dtsi` and
  `t8103-jxxx.dtsi`: `serial2: serial@235208000` on AIC IRQ 607 in the
  power domain `ps_uart2`, disabled in the SoC file and enabled for every
  T8103 board in `t8103-jxxx.dtsi`, with the alias `serial2`.
- Read for facts, nothing copied. No Apple file and no Apple device tree
  (D1, V3).

## What the card built

Each part has its mark (S1): E with the guest that exercises it, or D for
a part known from documentation only.

- **The agent's port in vmlab-hv** (`vmlab-hv-vmm/src/apple.rs`): a
  description's `com2` is the second serial port, the S5L model of H3 at
  `0x2_3520_8000` on AIC IRQ 607, with a socket and no log, in the
  snapshot section `apple/uart2` (`S5lUart::named`). The ports of an
  Apple machine are com1 and com2, each at most once, in that order.
  Without com2 the address stays absent, as before. E: Linux's
  `samsung_tty` on `ttySAC2`, and vmlab's agent on it.
- **The declaration** (`src/config/`): `board = "j274"` on a VM, a value of
  `Board` with the machine's limits: eight cores, four when unset, 8 or
  16 GiB, its NIC the LAN7800 of Z14. `m1n1 = "<path>"`, relative to the
  lab root, names the Mach-O; it is required on a `j274` VM, must exist,
  and is refused on every other VM. A `j274` template is refused with the
  words of Z16. The board refusals of phase raspi name the machine's own
  words and `phase asahi N27`.
- **The description** (`src/labd/hypervisor/vmlab_hv/describe.rs`,
  `board_machine`): `Machine::Apple(J274)`, `cpu_model = "apple-m1"`, a
  kernel boot whose `kernel` is the Mach-O, the VM's one disk on
  `apple_nvme`, the NIC a LAN7800 on the stream socket, the display
  `apple-boot-fb` with the USB keyboard and tablet of Z17, the first port
  as the serial log and the agent on `com2`.
- **The profile** `asahi`: `agent_transport = "board-uart"`, four vCPUs,
  8 GiB, `acpi_shutdown = false`.
- **The agent** (`guest/agent/src/unix/mod.rs`): the agent finds its port
  by `/chosen/vmlab,agent-uart` as on a Raspberry Pi (`raspi:RV3`), and
  now announces itself on `/dev/ttySAC*` too (F1).
- **The guest of the proof**: the stage `z15` of `scripts/asahi-linux.sh`,
  the 16K Linux 6.18.36 at EL2 (`linux-z15.config` over g1 and z5) with
  an initramfs of busybox, the aarch64 `vmlab-agent` and `init-z15`, and
  m1n1's variable `chosen.vmlab,agent-uart=/soc/serial@235208000` after
  `chosen.bootargs`.
- **The e2e scenario** `asahi` (`vm.asahi`): `e2e/labs/asahi` declares a
  scratch `j274` VM on the `asahi` profile; the scenario copies the
  Mach-O of `VMLAB_E2E_ASAHI_M1N1` into the lab and skips without it.
  `just e2e::run` mounts the file read-only.
- The manual (`reference/lab-file-vm`, both profile pages) and PRD §22.9.

## The proof of the row

### The e2e scenario

`just e2e::run --only asahi` on helios, with `VMLAB_E2E_IMAGE` and
`VMLAB_BUILD_IMAGE` of this card, from the checkout of commit `023e0abb`
(the later commits change formatting and documents only), and
`VMLAB_E2E_ASAHI_M1N1` the Mach-O of `asahi-linux.sh ... z15` built with
m1n1 v1.9.9 of `asahi-m1n1.sh` and the agent of `guest/build-agent.sh
linux-aarch64` at the same commit. Exit 0, `pass: 1 (of 1) on vmlab-hv`,
the scenario 123 s, of which the image build is not a part.

```
[asahi] $ vmlab validate  (cwd=/work/asahi)
[asahi] $ vmlab up  (cwd=/work/asahi)
[asahi] $ vmlab status -v  (cwd=/work/asahi)
      state=running ready=yes cached=yes hypervisor=vmlab arch=aarch64 cpus=4 memory=8GiB agent=023e0abbe
[asahi] $ vmlab exec mac -- cat /sys/firmware/devicetree/base/model  (cwd=/work/asahi)
[asahi] $ vmlab exec mac -- cat /sys/firmware/devicetree/base/chosen/vmlab,agent-uart  (cwd=/work/asahi)
[asahi] $ vmlab exec mac -- nproc  (cwd=/work/asahi)
[asahi] Apple Mac mini (M1, 2020), 4 cores, agent on /soc/serial@235208000
[asahi] PASS vm.asahi: m1n1 on the Apple M1 machine, agent readiness on the second serial port, exec
```

The agent's version in the status line is the commit the agent was built
at: the scenario sets `agent_update = false`, so the lab daemon did not
replace the one in the initramfs.

### Before vmlab: the machine at its control socket

The same Mach-O on the release `vmlab-hv` of the branch, with com1 and com2
sockets and no vmlab (`b1510/z15-boot.py` on helios, not committed). The
console shows the agent on the second port:

```
asahi init: 4 CPUs online
asahi init: agent on /soc/serial@235208000
asahi init: shell
vmlab-agent: the board's tree names /soc/serial@235208000 for the agent; serving on /dev/ttySAC2
```

A `Hello` frame written to the com2 socket came back as the agent's
`hello` event with the token, protocol version 2 and its features.

### P3

Unit tests in `just ci::check`:

- `vmlab-hv-vmm/src/apple/tests.rs`,
  `com2_is_the_second_serial_port_on_irq_607_and_its_socket`: com1 and
  com2, or com2 alone, validate; com2 before com1, com2 twice and a virtio
  port are refused; the second port is in the section `apple/uart2`, its
  transmit interrupt is IRQ 607 at the AIC, a byte the guest writes
  reaches the socket and a byte the socket sends reaches the receive FIFO,
  and the console log has none of it.
- `src/labd/hypervisor/vmlab_hv/describe.rs`,
  `a_j274_vm_is_the_apple_machine_booting_its_m1n1`: the description of
  a `j274` VM on `asahi` (above), the refusal without the Mach-O, eight
  cores and 16 GiB, and the refusals of nine cores, 2 GiB and a TPM.
- `src/config/validate.rs`,
  `a_j274_vm_names_its_m1n1_and_takes_the_limits_of_the_machine`.
- `src/profiles/mod.rs`,
  `the_raspberry_pi_profiles_put_the_agent_on_the_board_uart`, with
  `asahi`; `guest/agent/src/unix/mod.rs`,
  `the_uarts_are_com1_a_board_s_and_the_samsung_type_port`.

## Findings

- **F1. The agent did not announce itself on the M1's port.** The agent
  queues its hello every second on a UART, because the host waits for the
  guest to speak first on `board-uart`, and speaks first itself only for
  a guest whose template records an agent. It knew a UART by the names
  `/dev/ttyS*` and `/dev/ttyAMA*`; Linux names the Samsung-type ports
  `ttySAC<alias>`, so on a scratch VM no side would have spoken. The
  agent now takes `/dev/ttySAC*` as a UART (`is_uart`, with a test).
- **F2. The tree enables the second port on every T8103 board.** With no
  `com2` its address reads 0, and the probe of `samsung_tty` there costs
  about a second of the boot (below). A machine without the agent's port
  boots slower than one with it.
- **F3. The agent's property comes from the image.** m1n1 writes no
  property of the ADT's `/chosen` into the Linux tree, but it writes each
  of its `chosen.` variables there. So the image names the agent's port
  and not vmlab-hv's boot stage. An image without the variable has no
  agent port; a distribution's install (Z16) needs the line in the m1n1
  stage 2 that it boots.

## Speed (the bench pin of #1205)

The pin of #1205, `taskset -c 14-15,30-31`, around the boot of the z15
image on `apple-m1`: release builds of `next` at `8bcfe5dd` (the base of
this card) and of this card, alternating, five rounds, helios at a load
average of 17 to 22. The time is from the start of the process to `asahi
init: shell` in the serial log, polled every 20 ms (`b1510/bench.py` on
helios, not committed). "branch + com2" is the machine as vmlab describes
it, with the agent's port.

| Build | 1 vCPU (s) | median | 8 vCPUs (s) | median |
|---|---|---|---|---|
| base | 2.36, 2.40, 2.38, 2.34, 2.34 | 2.36 | 7.01, 7.31, 9.52, 7.33, 6.99 | 7.31 |
| branch | 2.40, 2.34, 2.32, 2.36, 2.30 | 2.34 | 6.83, 6.72, 7.97, 7.30, 7.02 | 7.02 |
| branch + com2 | 1.31, 1.33, 1.35, 1.31, 1.31 | 1.31 | 5.94, 5.52, 6.01, 5.24, 6.22 | 5.94 |

Base and branch are the same within the spread. The card adds one device
on the MMIO bus and one socket read to the poll of the events thread when
com2 is described, and no work on a path of compiled code. The aarch64
boot row of the bench did not run, as in Z3 to Z14: its inputs are not on
helios, and the card changes nothing of `virt`.

## Shared interfaces changed

- `vmlab-hv-devices`: `apple::uart::S5lUart::named`, a port with its own
  snapshot section (`S5lUart::new` keeps `apple/uart0`).
- `vmlab-hv-vmm`: `apple::map::{UART2, UART2_IRQ}`; an Apple machine
  takes `com2`.
- `vmlab`: `Board::J274`, `Board::machine` (in place of `Board::raspi`),
  `Board::cpus` (in place of `Board::CPUS`), `Vm::m1n1`, `VmPaths::m1n1`.
- `scripts/asahi-linux.sh` takes the stage `z15` with the agent as its
  fourth argument.

## Open

- A `j274` template, and the agent in a distribution's image through m1n1's
  variable: Z16.
