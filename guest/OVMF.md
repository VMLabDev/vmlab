# Build branded OVMF

The guest build runs `fetch-firmware.sh`, then `build-ovmf.sh` for x86_64.
Both `just guest-install` and `just guest-package` use this path.
To build only the firmware in the release toolchain container, run:

```sh
just buildbox::image
./build/run.sh bash -c './guest/fetch-firmware.sh x86_64 && ./guest/build-ovmf.sh'
```

The output is `guest/dist/firmware/x86_64/`. `BUILDINFO` records source pins,
compiler versions, the logo digest, and SHA256 hashes of CODE and VARS.
Debian's package version remains in `VERSION`. `COPYRIGHT` carries edk2 and
dependency notices from the pinned package. The build never installs firmware
or writes a VM's variable store.

## Source and configuration

Debian's `edk2` source package `2026.08+ds-2` repacks upstream
`edk2-stable202608`, commit `2970e5699ba6267f3384ffab20f96647578aebc8`,
with its submodule sources. The script pins the original and Debian archives
by SHA256 and applies Debian's patch series. A local DSC patch pins the iSCSI
default-value array to four bytes, removing inferred-size variation between
the DEC default `"yes"` and the component override `"no"`. The runtime value
remains `"no"`. The Python hash seed is fixed. Downloads are cached under
`guest/.cache/edk2/` only after their SHA256 matches, and a cached archive
that fails it is downloaded again. The fixed build epoch is the upstream commit's timestamp.

The build follows Debian's `debian/rules` for `OvmfPkg/OvmfPkgX64.dsc`,
X64, GCC, RELEASE/DEBUG, and 4 MiB flash. Both images enable CC measurement,
TPM2 and Debian's `UninstallMemAttrProtocol` shim workaround. The default CODE
disables edk2 networking and uses the reproducible iPXE option ROM. The
`.network.fd` variants retain HTTP boot, IPv6 and TLS and allow plain HTTP;
`firmware_network_stack = true` selects them per VM. See `ipxe/README.md`.
The secure-boot image additionally enables secure boot, requires SMM, and excludes
the UEFI shell. Firmware vendor and version identify vmlab. The build replaces
the logo asset and those identification strings relative to this configuration.
The iSCSI array-size patch changes data padding, not firmware policy.

Sources:

- https://deb.debian.org/debian/pool/main/e/edk2/edk2_2026.08+ds-2.dsc
- https://github.com/tianocore/edk2/tree/2970e5699ba6267f3384ffab20f96647578aebc8

## Variable-store compatibility

The bundled x86 firmware forces the boot-menu timeout to zero, including when
the host requests a menu. vmlab supplies attached disk, CD and NIC paths as
connection hints, so OVMF need not connect every possible boot controller.
The firmware does not copy these hints into the guest's persistent `BootOrder`
or prune its recovery entries. Missing or invalid hints retain edk2's full
connection fallback. A selected controller can still probe its own ports.

`features.json` beside CODE advertises `boot_hints: true`. Stock firmware,
older bundles and overrides without this capability receive no OVMF bootindex
or bootorder hints, because unpatched edk2 can rewrite persistent boot entries.

Each CODE image is 3,653,632 bytes. The VARS region is 540,672 bytes, making
4,194,304 bytes together. The flash starts at `0xffc00000`; CODE starts at
`0xffc84000`. No flash-layout PCD is changed. The build compares its generated
blank VARS byte for byte with the pinned Debian template and refuses a mismatch.
It discards the generated store and ships Debian's blank template unchanged.
The default Microsoft-enrolled template preserves Debian's PK, KEK and db,
including both certificate generations, and adds the pinned Microsoft x64 dbx
revocations. The original remains `OVMF_VARS_4M.ms.debian.fd`. Both stores keep
the same layout. `SECUREBOOT-BUILDINFO.json` records the default template's
inputs, output hash, complete inventory and Microsoft license. See
`secureboot/README.md`. Existing per-VM VARS retain their keys and boot entries.

## Build branded AAVMF

`build-aavmf.sh` builds the aarch64 CODE images from the same pinned source as
`build-ovmf.sh`: Debian's `edk2` `2026.08+ds-2` archives, upstream
`edk2-stable202608` at commit `2970e5699ba6267f3384ffab20f96647578aebc8`,
with Debian's patch series. `build-firmware.sh aarch64` runs it after
`fetch-firmware.sh aarch64`, which fetches Debian's stores and copyright
and runs `build-secureboot.sh aarch64`. To build only AAVMF in the release toolchain
container, run:

```sh
./build/run.sh bash -c './guest/fetch-firmware.sh aarch64 && ./guest/build-aavmf.sh'
```

The build follows Debian's `debian/rules` for `ArmVirtPkg/ArmVirtQemu.dsc`,
AARCH64, GCC and RELEASE. Both images take Debian's common flags (CC
measurement, HTTP boot, IPv6, TLS) and `PcdUninstallMemAttrProtocol=TRUE`.
The secure-boot image adds TPM2 with its configuration page, the Cavium
erratum 27456 workaround and secure boot, and excludes the UEFI shell. The
build differs from Debian only in the vmlab logo, the vendor, version and date
strings (`vmlab`, `2026.08+ds-2-vmlab`, `08/12/2026`, as for OVMF) and three
reproducibility patches: the shared iSCSI array-size pin and GenFw debug path,
and `aavmf/reproducible-source-path.patch`, which maps the build directory out
of ArmVirtPkg's compiler paths. ArmVirtPkg modules compile in a stack-protector
cookie that edk2's `build` draws from random lists
(`StackCookieValues32.json`, `StackCookieValues64.json`) unless they already
exist in the build directory. The script writes both lists first, from SHA-256
of fixed labels, so two builds give the same bytes. A cookie compiled into a
published image can be read from it, so a random list protects no more. The x86 boot patches (boot hints, no waits,
GOP size) are not applied, so aarch64 has no `features.json`, and there are no
DEBUG or native-network variants.

The cross compiler is Arm's GNU toolchain `14.3.rel1`
(`aarch64-none-linux-gnu`), pinned by sha256 in
`scripts/guest-toolchains.sh` (stage `aarch64`) and unpacked under `/opt` in
the build image. Ubuntu's `gcc-aarch64-linux-gnu` cannot be installed beside
`gcc-multilib`, which the guest agents need. `GCC_AARCH64_PREFIX` overrides the
choice, and a distro `aarch64-linux-gnu-gcc` on `PATH` is the last fallback.

Each CODE image is padded to 64 MiB, as Debian ships it, and copied sparse. The
build pads its generated blank VARS to the same size, compares it byte for byte
with Debian's `AAVMF_VARS.fd` and refuses a mismatch. It ships Debian's
`AAVMF_VARS.fd` and `AAVMF_VARS.ms.debian.fd` unchanged. The default
`AAVMF_VARS.ms.fd` adds Microsoft's pinned AArch64 dbx. Existing per-VM stores
keep their layout and keys. `BUILDINFO` in `guest/dist/firmware/aarch64/` records
the source pins, the full build command of each image, the compiler versions,
the input digests and the SHA256 of all four images. Two builds in a fresh
`ubuntu:24.04` container with these pins gave the same images:

- `AAVMF_CODE.fd`: `e3393a7e8c0554b26fa4fa051c851defd4e8c7265938e88d8a8a5e446d41e2a1`
- `AAVMF_CODE.secboot.fd`: `e1febd47a625f85b078afc353baf0ff6fd6437c1098f52badefc565f79243536`

With the boot logo patch (card #2888, `edk2/boot-logo-fw-cfg.patch`), one
build in the e2e image's firmware stage on helios on 2026-12-21 gave:

- `AAVMF_CODE.fd`: `8fa32389e9f7798a761fa7c8f458238d33738187029431d1ebeba7ee6c046daf`
- `AAVMF_CODE.secboot.fd`: `9ed86334e5cc7cf90a74148ae5e1b126de6be9b40d6a6eeddf3cb6b4f3490bbd`

## Per-VM boot logo

`edk2/boot-logo-fw-cfg.patch` changes `MdeModulePkg/Logo/Logo.c`, the driver
that gives BootLogoLib its logo, in all three builds (OVMF, AAVMF and
RISCV_VIRT). When the host supplies the fw_cfg file `etc/vmlab/boot-logo.bmp`,
the driver reads it, decodes it with BmpSupportLib and returns it in place of
the compiled-in `logo/Logo.bmp`. A missing file, a file over 8 MiB, a BMP that
BmpSupportLib rejects or one larger than 65535 pixels a side falls back to the
compiled-in logo. BootLogoLib draws whatever the driver returns and hands the
same pixels and position to the BGRT driver, so the ACPI BGRT table holds the
logo shown. vmlab writes the file only for a VM with its own `boot_logo`: a
24-bit uncompressed BMP with a 40-byte header, its black border trimmed and
scaled to fit 640x480 (`src/qemu/bootsplash.rs`). A VM without one gets no
file, so its machine description, and the online snapshots taken under it,
do not change. Firmware from another source ignores the file.

The patch changes every CODE image. One build in the e2e image's firmware
stage on helios on 2026-12-21 gave these x86_64 images; BUILDINFO records the
digests of each build:

| File | SHA256 |
| --- | --- |
| `OVMF_CODE_4M.fd` | `ffb029cb845dc8cc5d0ad2f4c83db8b1aa87a874858e1390fb25f108e839aeed` |
| `OVMF_CODE_4M.secboot.fd` | `c05455f92bfef301fbf15bd7e930a91fe24e2f97a6b2f7f10ee45b7732a5b2d4` |
| `OVMF_CODE_4M.network.fd` | `6f6ec1ba7e293609afc9fea9cce8fa0ee3b9f259df362aadc1b74fbfe683e8e2` |
| `OVMF_CODE_4M.secboot.network.fd` | `fa43b83f20c51f1be309319034eee76200cfe21089dccbfe7174e04b23d36eeb` |

## Diagnose firmware hangs

Set `firmware_debug = true` on an x86_64 OVMF VM to select the matching DEBUG
CODE image. Secure boot, the native-network selector and the existing VARS
remain unchanged. The build omits `DEBUG_ON_SERIAL_PORT`, so firmware logs
use I/O port 0x402 rather than taking over COM1. vmlab-hv captures port 0x402
alongside the guest UART in `serial.log`. Read it with
`vmlab logs <lab>/<vm>`. DEBUG is opt-in because logs are verbose and can expose
guest boot paths. It is not the performance benchmark build.

An override directory must contain the requested `.debug.fd` CODE variant;
there is no silent fallback to a RELEASE image. All eight combinations of
RELEASE/DEBUG, plain/secure and iPXE/native networking use the same flash layout.

## Set the boot display size

On an x86_64 OVMF VM, set both `firmware_width` and `firmware_height` to
request a GOP mode at boot. Width is 320..8192 and height is 200..8192. The host
passes decimal ASCII in fw_cfg files `opt/vmlab/gop-width` and
`opt/vmlab/gop-height`. The bundled firmware applies a valid pair ahead of the
persisted platform preference without writing it back to VARS. Missing,
malformed or out-of-range pairs leave the existing NV/default path unchanged.

The GPU must expose the requested mode; otherwise its normal mode fallback
applies. These files set the firmware's boot default, not the running guest's
resolution, and do not implement live viewer resizing. Overrides must advertise
`gop_resolution: true` in `features.json`; unsupported firmware is reported
rather than silently ignoring an explicit size request.

## Add trusted lab signers

`enroll-secureboot.py` creates an optional Microsoft-plus-lab VARS template
from public certificates. It preserves Microsoft's trust and never overwrites
an existing output. Select the new template with `secure_boot_vars`; existing
VM stores remain untouched. See `SECUREBOOT.md` for the command, invariants
and option-ROM policy. No production vmlab signing identity is bundled.

## Replace the logo

The source and rendering command are documented in `logo/README.md`. Rebuild the
guest assets after changing the rendered BMP. No firmware lookup names change.

## vmlab-hv firmware inputs

vmlab uses the local `vmlab-hv-proto` crate under `hv/crates/`. Build vmlab
and vmlab-hv from the same checkout. Older binaries that lack support for
`MachineDescription.fw_cfg` reject that field at launch.

For OVMF, vmlab passes the requested resolution inline in
`MachineDescription.fw_cfg` as decimal ASCII. For a SeaBIOS splash, it passes
the host file for `bootsplash.jpg` and a little-endian `u16` delay in
`etc/boot-menu-wait`. The delay is zero for bundled POST branding and 1000 ms
for the stock fallback. Only the stock fallback sets `Boot::Firmware.boot_menu`
to true.

The hypervisor captures the read-only inputs at launch. A changed firmware
input can invalidate a saved snapshot, so preserve the original splash and
resolution when restoring one. See [Extra firmware files](../hv/docs/control-protocol.md#extra-firmware-files).

## Logo PR baseline outputs

The initial logo PR build on 2026-11-02 uses GCC 13.3.0, binutils 2.42, NASM
2.16.01 and iasl 20230628 in the Ubuntu 24.04 build container. The hashes below
identify that baseline; current variant hashes are in the generated BUILDINFO.

| File | SHA256 |
| --- | --- |
| `OVMF_CODE_4M.fd` | `17c3df4323e255cb0ce7d9ae185500c40445978d63ff5222223ce36dfd4c59cf` |
| `OVMF_CODE_4M.secboot.fd` | `b443691b95c921c18d32cf6e3ddf21271e276f29fa08b3bf1d2243f3ee99150c` |
| `OVMF_VARS_4M.fd` | `5d2ac383371b408398accee7ec27c8c09ea5b74a0de0ceea6513388b15be5d1e` |
| `OVMF_VARS_4M.ms.fd` | `42ca3d90cbabb32c797f0253c26bead4bee9790f18cccf43993a88fa033ffa29` |

Ubuntu 24.04.4 boots under QEMU and vmlab-hv with a copy of an existing
540,672-byte VARS file. Its BGRT status is valid, and its BGRT bitmap matches
`logo/Logo.bmp` byte for byte. An existing Windows 11 template clone boots under
QEMU with its copied VARS and TPM state, reports `Confirm-SecureBootUEFI = True`,
and displays the wordmark with the Windows spinner. QEMU SeaBIOS displays the
JPEG splash. The source clones' VARS hashes and disk modification times remain
unchanged. Installed firmware and the owner's lab VMs are not modified.
