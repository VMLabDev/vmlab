---
slug: phase-macos-m1-mc2
kind: verification
created: 2026-12-07
card: 1726
---

# MC2 of phase macos-m1: the inventory of the restore image and the tree

The report of row MC2 of `DESIGN.md`: MU4 to MU6, MU18 and HM1. The codes
are those of the design. Every fact is *measured* on helios on 2026-12-07,
as the account vmlab, by the checklist F5 (MQ1, MD9), from the restore
image that `just apple-assets::fetch` downloaded (MD7), at the commit
`b3012ade7` of the branch `card-1726`.

By V6 and MD10 this report holds names, counts, sizes, digests of whole
files, and `reg` and interrupt numbers. It holds no value of a property of
the tree and no byte of an Apple file. No Apple binary was disassembled or
changed (MD2, MD3). The traces stay on helios under `b1726` (F4).

## How it was read

- **F5 steps 1 and 2.** The image went to
  `/home/vmlab/apple-assets/macos/13.5/restore.ipsw` (mode 0700 directory,
  owned by vmlab, outside every checkout and `/var/build/cache`), and
  `just apple-assets::link` linked the manifest path of the checkout to it.
  `git status --porcelain` was empty and `just ci::apple-assets` passed
  before and after.
- **The archive and the manifest** were read with a Python script
  (`zipfile`, `plistlib`): the build identities of `BuildManifest.plist`,
  the path each key selects, and for each selected file its size, its
  SHA-256 and the first fields of its container.
- **The files the boot stage reads** went through the readers of the boot
  stage itself, in a program outside the repo that links
  `vmlab-hv-firmware` and `vmlab-hv-vmm` of this commit:
  `boot_set::kernel_collection` (MC3), `boot_set::trust_cache`,
  `boot_set::device_tree` with `adt::decode_foreign` (MC4),
  `macos_tree::check` (V4) against `apple::model_map`, `macos_tree::fill`
  (V3), and the APFS reader and checker of MC12a.
- **The disk images** were unpacked with `7z` into the ignored work folder.
- The tools, the extracted files and the full outputs are under
  `/home/vmlab/src/stc/b1726` on helios. Nothing was copied off helios.

Sources read: the restore image (MQ2) and this repo. No text of T1 to T9
was needed beyond what the readers already encode.

## MU4: the image and the files the J274 identity selects

**The image.** `UniversalMac_13.5_22G74_Restore.ipsw`, 12,893,195,726
bytes, SHA-256
`a42a5ba126a4a35bae9f3dcd64565abc2232e9f3954c658cf5cab5bd92f9d191`. Its
SHA-1 agrees with the manifest's (from api.ipsw.me). Both facts are now in
`hv/apple-assets/MANIFEST.toml` (AM4).

**The archive.** A ZIP of 1,031 members in 24 top-level entries: 320
`.im4p`, 48 `.im4m`, 209 `.plist`, 102 `.smc`, 65 `.bin`, 11 `.trustcache`,
7 `.dmg`, 5 `.root_hash`, 2 `.mtree`, four kernel collections
(`kernelcache.release.mac13g`, `.mac13j`, `.mac14g`, `.mac14j`) and others.

**The build identities.** 72, three for each of 24 device classes. The
J274 (`j274ap`) has three:

| Identity | Variant | Restore behaviour | Keys |
|---|---|---|---|
| 1 | Customer Erase Install (IPSW) | Erase | 52 |
| 25 | Customer Upgrade Install (IPSW) | Update | 52 |
| 49 | macOS Customer | Erase | 26 |

The two IPSW identities differ in one file only: the restore RAM disk
(`096-63036-083.dmg` for an erase, `096-63048-082.dmg` for an update) and
its trust cache. Four keys (`ftap`, `ftsp`, `rfta`, `rfts`) name no path.
Together the three identities select **42 files**. MR6: where the image
holds several builds of a file, the J274 selects `kernelcache.release.mac13g`
and `Firmware/all_flash/DeviceTree.j274ap.im4p`.

**The boot set** (the files the boot stage of L2 reads, and the disk):

| Key | File | Container | Compression | Size | SHA-256 |
|---|---|---|---|---|---|
| `KernelCache`, `RestoreKernelCache` | `kernelcache.release.mac13g` | IM4P `krnl`, no key bag | LZFSE (`bvx2`), field 6 present | 25,579,919 | `49847f11a6880e37867ef85fce54ea80e8a15cd41074182a25b0496eafb00bd8` |
| `DeviceTree`, `RestoreDeviceTree` | `Firmware/all_flash/DeviceTree.j274ap.im4p` | IM4P `dtre`, no key bag | LZFSE (`bvx2`), field 6 present | 36,581 | `7a5e91b880a3b5623e6255bd0c724b676e58358543b489d45b8eb1669cf4a27b` |
| `StaticTrustCache` | `Firmware/096-63007-081.dmg.trustcache` | IM4P `trst` | none | 329,161 | `aa1e7c6c505c10656d0adfafed1b6cc6e298079b191857a75662151a5979cd9f` |
| `SEP`, `RestoreSEP` | `Firmware/all_flash/sep-firmware.j274.RELEASE.im4p` | IM4P `sepi`, **key bag present** (encrypted, M10) | no field 6 | 6,179,054 | `021bea9c01646b2ffb17c910a4fda886a585d8c9a086a20405d7089f1e5a9acb` |
| `OS` | `096-63007-081.dmg` | UDIF disk image (`koly`) | stored in the ZIP | 7,481,685,376 | `1fcb02721ed31db9ce42aebcebe51f384ffbbad92390c57940ccfcb76e5e8722` |
| `SystemVolume` | `Firmware/096-63007-081.dmg.root_hash` | IM4P `isys` | none | 229 | `515eae20bef10f1e224af4ce32768da12d1a73d62ce20484190e6a1dd98448e4` |
| `Ap,SystemVolumeCanonicalMetadata` | `Firmware/096-63007-081.dmg.mtree` | IM4P `msys` | none | 52,777,976 | `2a10404bf81febd300a0d45e9276c1f1ad18368510c3e2bf9c43cae8f75bab2e` |
| `Cryptex1,SystemOS` | `096-62994-081.dmg` | raw APFS container | none | 4,431,282,176 | `f6d5892937877947f4f8df0b1379923668f904f69c32dc443dc992e7243d2f68` |
| `Cryptex1,SystemTrustCache` | `Firmware/096-62994-081.dmg.trustcache` | IM4P `trcs` | none | 3,311 | `b1ccd9e5b21ed6954bfb58c82a837708877255cc38b41e36ca4894181e09f50c` |
| `Cryptex1,SystemVolume` | `Firmware/096-62994-081.dmg.root_hash` | IM4P `cssy` | none | 229 | `f50fc7193680f08dd47e5748679d4b21953fd09568640262fc8a60026e69fb70` |
| `Cryptex1,AppOS` | `096-63034-082.dmg` | raw APFS container | none | 18,874,368 | `d51423bf6b2614a21c99e6e4823d27487015eebf14c421362d96941801d1e6fe` |
| `Cryptex1,AppTrustCache` | `Firmware/096-63034-082.dmg.trustcache` | IM4P `trca` | none | 1,775 | `13da9bafa53fc34e6133b3521ebcbd88c507e8705eb04ad098a8166d31e81f26` |
| `Cryptex1,AppVolume` | `Firmware/096-63034-082.dmg.root_hash` | IM4P `casy` | none | 229 | `80e215527ee7086cc773fcc5a58fa5fb1018c83bc0ece3079e00905b198de343` |
| `BaseSystem` | `022-15462-082.dmg` | UDIF disk image (`koly`) | deflated in the ZIP | 1,815,115,416 | `12d11461f4a2726e5451da04cde0603ed9e4e3ba6ed138be0b9ad3c05a4ce4bb` |
| `Ap,BaseSystemTrustCache` | `Firmware/022-15462-082.dmg.trustcache` | IM4P `bstc` | none | 23,303 | `632db19dc919ecc0e83ea004c2c6a2f79ba1a36d42cd081c04ccced37d516a58` |
| `BaseSystemVolume` | `Firmware/022-15462-082.dmg.root_hash` | IM4P `csys` | none | 229 | `1529605f724631e95f3c1574f8d0bc8feb5e964fc201d4d32954e1ec8b9b7b5d` |
| `RestoreRamDisk` (erase) | `096-63036-083.dmg` | IM4P `rdsk` | none | 165,675,035 | `acf83603b256aed716975442fa7840de812e764e706ead9567f2628a676f0293` |
| `RestoreTrustCache` (erase) | `Firmware/096-63036-083.dmg.trustcache` | IM4P `rtsc` | none | 9,507 | `84651784de81df4cdc00956c7c8ef7876cde10a01dc19255562e8e2baab2ac3e` |
| `RestoreRamDisk` (update) | `096-63048-082.dmg` | IM4P `rdsk` | none | 165,675,035 | `f6917726eb45bb6c80019345f9ed743925b009309535a980b9cbc95dfe668e82` |
| `RestoreTrustCache` (update) | `Firmware/096-63048-082.dmg.trustcache` | IM4P `rtsc` | none | 9,529 | `75d29d34a02dee7dcac0e9321cf8213b2ac9a3f3850370461547d556364d91e0` |

**The other 22 files** are firmware of iBoot's stages and of coprocessors.
Each is an IM4P. With a key bag (encrypted) and field 6: `LLB` (`illb`),
`iBSS` (`ibss`), `iBEC` (`ibec`), `iBoot` (`ibot`), `iBootData` (`ibdt`).
A plain 64-bit Mach-O payload: `AOP` (`aopf`), `SIO` (`siof`), `ANE`
(`anef`), `AVE` (`avef`), `DCP`/`Ap,DCP2`/`RestoreDCP` (`dcpf`), `PMP`
(`pmpf`). An LZFSE payload with field 6: `ANS` (`ansf`), `RestoreANS`
(`rans`). Another payload: `GFX` (`gfxf`), `Ap,CIO` (`ciof`), `Ap,TMU`
(`tmuf`), the logos (`logo`, `recm`, `rlg1`, `rlg2`) and the boot chime
(`aubt`). `SE,UpdatePayload` (`Stockholm7.RELEASE.sefw`) is no IM4P.

**The readers of the boot stage accept the real files.**

- `boot_set::kernel_collection` reads the kernel file: IM4P `krnl`,
  unpacked from LZFSE to 96,174,080 bytes, a Mach-O of file type `0xc`
  (`MH_FILESET`) with 7 segments and 352 file set entries, one of them
  `com.apple.kernel`. L2a to L2c hold for the real file.
- `boot_set::trust_cache` unwraps each of the five trust caches. The
  static one, the two cryptex ones and the BaseSystem one are of version 2
  (a 24-byte header and 24-byte entries); the restore RAM disk's is of
  version 1 (22-byte entries). Entry counts: static 13,713, BaseSystem 969,
  SystemOS cryptex 136, AppOS cryptex 72, restore RAM disk 430.
- `boot_set::device_tree` reads the tree (below).

## MU18: the form of the system volume

| Image | Partitions | APFS container | Volume | Role | Sealed | Integrity metadata | Snapshots |
|---|---|---|---|---|---|---|---|
| `OS` (`096-63007-081.dmg`) | GPT: a 200 MiB EFI System Partition and one APFS partition | 2,330,112 blocks of 4 KiB | `Macintosh HD` | system | **no** | no | 0 |
| `Cryptex1,SystemOS` | none (the container itself) | 1,081,856 blocks | `RomeG22G74.arm64eSystemCryptex` | none | yes | yes | 0 |
| `Cryptex1,AppOS` | none | 4,608 blocks | `AppCryptex` | none | yes | yes | 0 |
| `BaseSystem` | GPT: one APFS partition | 459,776 blocks | `macOS Base System` | system | yes | yes | 0 |

- **The system volume of the image is not sealed** and has no snapshot.
  The seal is made when macOS is installed. What the image gives for it is
  the canonical metadata (`.mtree`, `msys`) and the root hash
  (`.root_hash`, `isys`). This bears on B3 and MU14: the value the kernel
  checks the root against is a file of the image, and the volume that
  matches it is one that an installer (or B6b) seals.
- **The image gives no data volume.** Each container has one volume. The
  BaseSystem's top-level links point into `System/Volumes/Data`, which the
  install creates (MU15, MU22 are unchanged).
- **The shared library cache is in the SystemOS cryptex**, a sealed volume
  of its own with its own trust cache and root hash (B4, MU17).

**The APFS checker of MC12a refuses all four real containers**, by these
rules and counts (the details stay on helios):

| Container | Violations | Rules |
|---|---|---|
| `OS` | 785,407 | `xfields` 411,693, `dir-entry` 338,167, `parent` 35,544, `private-directory`, `root-directory`, `volume-group` (1 each) |
| `Cryptex1,SystemOS` | 144 | `btree-order` 134, `btree-level` 3, `node-hash` 3, `btree-counts`, `private-directory`, `root-directory`, `sealed-volume` (1 each) |
| `Cryptex1,AppOS` | 2 | `btree-order`, `sealed-volume` |
| `BaseSystem` | 2 | `btree-order`, `volume-group` |

Containers that Apple's code made break rules of the checker, so those
rules are stricter than Apple's writer, or read a layout differently. This
is the input that MU20 waits for (BR2: O1, O4, O7, O8 of `OPEN`). Fixing
the checker is for MC12, not for this card.

## HM1: the tree by `compatible`

`DeviceTree.j274ap.im4p` unwraps (IM4P `dtre`, LZFSE) to a tree of
**316 nodes and 4,091 properties, 6 levels deep**. `/` has 19 children:
`chosen options cpus aliases memory pram vram socd-trace-ram hibernate amfm
arm-io buttons port-usb-c-1 port-usb-c-2 sacm defaults product iboot-syscfg
osenvironments`. `/arm-io` has 128 children. 103 nodes have no
`compatible`. The other 213 have 85 distinct first `compatible` strings.

Each string is sorted by M11 and the device modules of the model
(`vmlab-hv-devices/src/apple/`): a model exists, a register file exists,
in work (`asahi:Z23` to `asahi:Z30`, `gs1:`), or nothing.

| Class | Strings | Nodes |
|---|---|---|
| A model exists | 17 | 62 |
| A register file | 5 | 10 |
| In work | 4 | 5 |
| Nothing | 59 | 136 |

**A model exists** (string, count): `J274AP` 1, `arm-io,t8103` 1,
`apple,icestorm` 4, `apple,firestorm` 4, `aic,1` 1, `uart-1,samsung` 2,
`wdt,t8101` 1, `dart,t8020` 23, `iop,ascwrap-v4` 8 (the ASC and RTKit: ans,
aop, dcp, dcpext, gfx-asc, pmp, sio, smc), `sart,coastguard` 1,
`i2c,t8101` 4, `usbc,manager` 1, `usbc,cd3217` 2, `usb-drd,t8103` 2,
`apcie,t8103` 1, `apcie-bridge` 3, `spmi,gen1` 3.

**A register file**: `pmgr1,t8103` 1, `atc-phy,t8103` 2, `gpio,t8101` 4,
`pmu,spmi` 2, `nco,t8101` 1.

**In work**: `gpu,t8103` 1, `iommu-mapper,gfx` 1, `disp0,t8103` 1,
`dcp-expert-v1` 2.

**Nothing** (string, count): `acio` 2, `admac,t8103` 2, `aes,s8000` 1,
`aft,t8101` 1, `ane,t8020` 1, `apciec,t8103` 2, `aqc-i2c,aqc107` 1,
`atc-dpin,t8103` 4, `atc-dpphy,t8103` 2, `atc-dpxbar,t8103` 2,
`audio-control,cs42l83` 1, `audio-control,tas5770` 1,
`audio-data,audio-loopback` 1, `audio-data,cs42l83` 1,
`audio-data,cs42l83-input` 1, `audio-data,tas5770` 1, `avd,t8103` 1,
`ave2` 1, `bluetooth,n88` 1, `btm` 1, `buttons` 1, `clpc,t8103` 1,
`diagnostic-data,format1` 1, `dispext0,t8103` 1,
`display-crossbar,t8103` 1, `dock,usb-c` 2, `dwi,t8103` 1,
`error-handler,t8101` 1, `event-log-handler,t8101` 1, `iboot,boot` 1,
`iommu-mapper` 33, `iop,m3wrap-v2-acio` 2, `iop-nub,rtbuddy-v2` 10,
`iop-nub,sep` 1, `iop-sep,ascwrap-v4` 1, `jpeg,t8101` 2, `mca,t8103` 4,
`mca-switch,t8103` 1, `mcaCluster,t8103` 3, `mcc,t8103` 1,
`mtrtempsensor,t8020` 2, `nfc,primary,gpio` 1, `nfc,primary,spmi` 1,
`nor-flash,spi` 1, `nvram,chrp` 1, `pciec-apiodma,t8103` 2,
`pciec-bridge` 2, `ppm,passthrough` 1, `pwm,t8101` 1, `sacm,1` 1,
`scaler,t8103` 1, `sio-dma-controller` 1, `smc-pmu` 1, `smc-tempsensor` 1,
`soc-tuner,t8020` 1, `spi-1,spimc` 1, `tempsensor,t8020` 17,
`usb-xhci,FL1100` 1, `wlan-pcie,bcm4378` 2.

Of the 36 nodes of the model's own tree (`apple::tree`, the m1n1 path),
35 are at the same path in the user's tree; the one it lacks is `/vmlab`.
Of the 19 nodes of the model's map (`apple::model_map`), the user's tree
lacks `/arm-io/i2c4`.

Two strings that the order of S4 names have no model: `nvram,chrp`
(`anvram`, H7, MU10) and `nor-flash,spi` with `spi-1,spimc` (the SPI flash
of H7). `iop-nub,rtbuddy-v2` (10) and `iommu-mapper` (33) are the kernel's
nubs and mappers for the coprocessors and DARTs above: they name no
registers of their own that this report counted.

## V4 on the real tree: two differences, and the boot stage refuses it

`macos_tree::check` refuses the restore image's own tree with two
differences. This is what `user_tree` in `vmlab-hv-vmm/src/apple.rs` would
do at a boot today.

- **D1. `/chosen chip-id`.** The file holds a 4-byte value of zeros there
  (iBoot fills it), without the template flag. V4 compares it with
  `0x8103` before the fills run, so every unfilled tree from a restore
  image is refused. The row `V3d chip-id` (`IfPresent`) would fill it
  after the check.
- **D2. `/arm-io/smc reg 1`.** The map expects index 1 at `0x23fe00000`
  (the SMC's SRAM, from `asahi:W4`). The tree's `smc` node has 3 `reg`
  entries, at `0x23e400000`, `0x23e050000` and `0x23e810000`. Index 0
  agrees. The SRAM window is not a `reg` entry of the `smc` node.

Every other node of the map that the tree has agrees in `reg` and
interrupts.

## The template properties by name (M9, V3)

**47 properties have the template flag**, on 10 nodes:

| Node | Count | Names |
|---|---|---|
| `/` | 8 | `regulatory-model-number country-of-origin config-number serial-number mlb-serial-number region-info model-number model-config` |
| `/chosen` | 15 | `coverglass-color mac-address-bluetooth0 software-behavior backing-color marketing-software-behavior housing-color cover-glass-material mac-address-ethernet0 enclosure-material backing-glass-material mac-address-ethernet1 repair-status mac-address-wifi0 marketing-hardware-behavior software-bundle-version` |
| `/product` | 3 | `panel-serial-number display-backlight-compensation display-temp-compensation` |
| `/product/audio` | 2 | `speaker-trim-gains speaker-thiele-small` |
| `/arm-io/bluetooth` | 7 | `bluetooth-tx-calibration local-mac-address bluetooth-taurus-calibration-bf bluetooth-taurus-cal-tmp1 bluetooth-taurus-cal-tmp2 bluetooth-rx-calibration bluetooth-taurus-calibration` |
| `/arm-io/wlan` | 4 | `wifi-rfem-info wifi-calibration-msf local-mac-address wifi-antenna-sku-info` |
| `/arm-io/i2c3/aqc-a` | 2 | `local-mac-address extlom-mac-address` |
| `/arm-io/usb-drd0`, `/arm-io/usb-drd1` | 2 each | `host-mac-address device-mac-address` |
| `/arm-io/apcie/pci-bridge2/lan-1gb`, `.../lan-10gb` | 1 each | `local-mac-address` |

So the flag marks identity and calibration only (V3j, V3k). The security
state, the boot volume, the nonce, the memory map and the RAM size carry
no flag: iBoot writes them over properties without it, or adds them.

**The fills (`macos_tree::FILLS`, 32 rows) against the tree.** With the
inputs of a boot, `fill` writes 25 properties, leaves 3 pending (`/chosen
boot-manifest-hash` MC11, `/chosen nvram-proxy-data` MC8,
`/chosen/carveout-memory-map AAPL,phandle` MC16) and zeroes 42 template
properties. Of the 47, the rows of V3j fill 5 (`/ serial-number` and the
four `/chosen mac-address-*`). Rows whose property the tree lacks:

- written anyway (`Always`): the five `/chosen/memory-map` entries,
  `/chosen dram-base`, `dram-size`, `system-firmware-version`, and
  `/defaults serial-device`;
- writing nothing (`IfPresent`): `security-domain`, `boot-uuid`,
  `boot-objects-nonce`, `nvram-total-size`. The tree has, by name,
  `boot-nonce`, `apfs-preboot-uuid`, `nvram-bank-size`, `nvram-bank-count`
  and `nvram-current-bank` in `/chosen`, which are the likely names of
  these rows for the J274.

## MU5: the security state by name

`/chosen` has 80 properties and 10 children (`manifest-properties
manifest-object-properties boot-object-manifests secure-boot-hashes
memory-map carveout-memory-map lock-regs iBoot memory-report asmb`). Its
security state, by name, without values:

- in `FILLS` (V3e), present: `effective-production-status-ap`,
  `effective-security-mode-ap`, `certificate-production-status`,
  `certificate-security-mode`; absent: `security-domain`;
- present and in no row: `effective-production-status-sep`,
  `effective-security-mode-sep`, `production-cert`, `development-cert`,
  `secure-boot`, `security-downgradable`, `debug-enabled`,
  `allowed-boot-args`, `system-trusted`, `non-apple-or-untrusted-code`,
  `amfi-allows-trust-cache-load`, `amfi-exec-req-tc`,
  `csr-allow-device-configuration`, `allow-whitelist-disable`,
  `allow-ap-nonce-retrieval`, `image4-supported`, `crypto-hash-method`,
  `boot-type`, `osenvironment`, `sepfw-load-at-boot`,
  `consistent-debug-root`, `disable-transport-rm`, `enable-user-rm`,
  `enable-sep-rm`.

The values a production machine has stay MU5 for MC5: this card records
names only (MD10). By ST5 a later row takes the production value of each,
not the value that turns a check off.

## MU6: the serial ports

- The tree names three serial nodes: `/arm-io/uart0` and `/arm-io/uart2`
  (`uart-1,samsung`, the model's `UART0` and `UART2`), and
  `/arm-io/dockchannel-uart` with no `compatible`.
- `/defaults` has 20 properties and **no `serial-device`**. `/aliases`
  has 4 properties, none named for a serial port. So the restore image's
  tree selects no console: iBoot or the loader does, as m1n1 does (M8),
  and the row `V3n` (`Always`) writes it.
- Which terminal devices Apple's driver makes needs a boot: MC5.

## What is open

- D1 and D2 stop a boot of the user's tree in the boot stage as built
  (fixed by card 1747, see the addendum).
  Both belong to the code of MC4 (`macos_tree::check`, `apple::model_map`)
  and need a card of their own. This card adds no feature code.
- The checker of MC12a refuses Apple's own containers (MU20).
- The `IfPresent` rows whose names the tree lacks (above) wait for the
  card that owns each class.
- The restore RAM disk's `rdsk` payload was not read.

## Addendum (card 1747): D1 and D2 fixed, the real tree accepted

Measured on helios on 2026-12-07, as the account vmlab, by the checklist
F5, at the commit `5ea3324e0` of the branch `card-1747`. The tree file
`Firmware/all_flash/DeviceTree.j274ap.im4p` was taken from the linked
restore image into the work folder `b1747`, and a program there that
links `vmlab-hv-firmware` and `vmlab-hv-vmm` of that commit ran
`boot_set::device_tree`, `macos_tree::fill` and `macos_tree::check`
against `apple::model_map` (with the ANS2). `git status --porcelain` was
empty and `just ci::apple-assets` passed before and after.

- **D1.** The fills run first and V4 checks the filled tree. The row
  `V3d chip-id` writes the machine's chip where the tree's value is all
  zeros, and keeps any other value for V4 to check. The unfilled tree is
  still refused on `/chosen chip-id`, and only on it.
- **D2.** The map checks the SMC by its first `reg` only. The SRAM window
  is a region of the model's map, not a `reg` entry of the real `smc`
  node (3 entries).
- **The filled tree.** 47 template properties, 26 written by V3 (one more
  than above: `chip-id`), 3 pending, 42 zeroed. V4 accepts it. Of the 21
  nodes of the map, 1 is absent from the tree (`/arm-io/i2c4`), which is
  logged and not a difference.

## Addendum (card 1755): the APFS checker accepts the four containers

Measured on helios on 2026-12-08, as the account vmlab, by the checklist
F5, at the commit `c94da6cb8` of the branch `card-1755`. The four
containers were taken from the linked restore image into the work folder
`b1755` (the two GPT images unpacked with `7z` to their APFS partition),
and a program there that links `vmlab-hv-firmware` of that commit ran
`check::check` on each. `git status --porcelain` was empty and
`just ci::apple-assets` passed before and after. Facts of the open
implementations linux-apfs-rw and apfsprogs were read by MD8 (MQ13 yes),
and nothing of them was copied.

**Before and after**, violations by rule:

| Container | Before (MC2) | After |
|---|---|---|
| `OS` | 785,407 | 0 |
| `Cryptex1,SystemOS` | 144 | 0 |
| `Cryptex1,AppOS` | 2 | 0 |
| `BaseSystem` | 2 | 0 |

**The causes**, each a line of `OPEN` in `apfs/mod.rs`:

- **O7, a fault of the reader.** `xf_used_data` counts the padded data
  without the array of `x_field_t`, where page 108 counts both. The reader
  refused those inodes, and the inodes it lost made `xfields` 411,693,
  `dir-entry` 338,167, `parent` 35,544 and `root-directory` and
  `private-directory` of `OS`.
- **O21, a fault of the reader.** In a sealed volume `binv_child_oid` is the
  child's identifier less `apfs_root_tree_oid`, where page 127 calls it the
  identifier. Read as the identifier it names no node or the wrong node:
  `btree-order` of `AppOS` and `BaseSystem`, and `btree-order` 134,
  `btree-level` 3, `node-hash` 3, `btree-counts`, `root-directory` and
  `private-directory` of `SystemOS`.
- **O22, a rule too strict.** On a system volume with
  `APFS_FEATURE_VOLGRP_SYSTEM_INO_SPACE` the root and the private directory
  are inodes 2 and 3 with the parent `ROOT_DIR_PARENT`, named by entries
  in `ROOT_DIR_PARENT`, where page 96 adds `UNIFIED_ID_SPACE_MARK`. The
  checker takes either number, and an entry in `ROOT_DIR_PARENT` only when
  it names one of the two.
- **O23, a rule too strict.** The group flag is set with a zero
  `apfs_volume_group_id` (`OS`, `BaseSystem`), where page 59 asks both or
  neither. The checker refuses a group without the flag only.
- **O24, a rule too strict.** The two cryptex volumes are sealed with no
  role, where page 150 asks the system role. The checker takes the system
  role or none.

**The open items of MU20:**

- **O1 confirmed.** Every object read carries the Fletcher check value as
  the reader computes it. No `object-checksum` violation in the four.
- **O4 confirmed for case-insensitive volumes.** All four volumes are
  case-insensitive. Directory entry keys: 402,194 (`OS`), 7,023
  (`SystemOS`), 1,996 (`AppOS`), 57,027 (`BaseSystem`), every one hashed,
  none in both forms or neither. No case-sensitive volume was read.
- **O7 corrected**, as above.
- **O8 confirmed.** On the three sealed volumes the root hash is the hash
  of the root node, and every hashed parent holds the SHA-256 of the whole
  child node: 165, 10,726 and 5,556 links (`AppOS`, `SystemOS`,
  `BaseSystem`), no `node-hash` violation.

Each changed rule has a made-up case in `apfs/tests.rs` that writes what
Apple's containers hold and is accepted, and one that breaks the rule and
is refused. The tests of the module and the fuzz target pass.
