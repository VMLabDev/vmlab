# Release gate

R1. Wait until the current version finishes its required e2e run before
cutting another version. Keep fixes on the frozen release branch.

R2. Run `just ci::check` first on the exact pushed release commit. Once it
passes, run the following steps on that same commit, in order.

| Version | Required after `just ci::check` |
| --- | --- |
| Pre-release (`--pre-release`) | Only the small vmlab-hv e2e set (100 checks on 2027-01-02) |
| Full release (`--release`) | [`just ci::hv-gate`](hv-gate.md), then the whole vmlab-hv e2e suite |

For a pre-release, run

```sh
just e2e::run --hypervisor vmlab --only template core guest network snapshots shares_windows machine_install
```

For a full release, a failed hypervisor gate blocks e2e and publication.
Once it passes, run `just e2e::run --hypervisor vmlab` without a filter.
Outside full releases, run the hypervisor gate and whole suite only by
hand. There is no regular full test.

R3. Require all steps for the version to pass, including one complete green
run of its required e2e set on the exact commit to be merged. The eventual
main merge must have the same tree. Only a named failed e2e scenario can
receive a written waiver on the release card. Each waiver names the scenario,
failure, risk, reason for accepting it and approving lead. List skipped or
unrun scenarios in the required set explicitly and never count them as passes.
Repeat the required steps if the release commit changes.

## Reserve helios

The release lead reserves the host for the whole release e2e, including
setup and teardown. No other heavy vmlab run (including merge queue work)
may overlap. Coordinate with the lead before starting, observe the project
calendar and hardware reservations, and never stop another worker's process.

The shared wrapper `/var/build/cache/vmlab/bin/heavy` checks
`/var/build/cache/vmlab/heavy.hold` before admitting new work. The lead creates
that file exclusively (do not overwrite another hold), recording the release,
owner and run ID. Existing runs are not stopped: wait for both `slot1.lock`
and `slot2.lock` to drain. Hold both slot locks while setting up the reservation
to close the admission race, then release them before starting e2e.

Mark the release invocation with `VMLAB_HEAVY_RELEASE=1` while `/var/build/cache/vmlab/heavy.hold` reserves the host.
Keep all other workers and merge jobs paused, with no queued wrapper commands,
and start the release via `terrarium run` through the heavy wrapper.
If the host cannot be drained and other admissions paused, do not
start. Keep the reservation through teardown, remove only your own hold,
and tell the lead when the host is free. On interruption, record the hold
owner and unfinished run on the release card before handing off.

## Exact-tree release-card checklist

Card comments and waivers are free text, so use this manual checklist rather
than treating a parser of comments as an approval gate.

A1. In a clean full checkout, record the version kind, `git rev-parse HEAD`
and `git rev-parse 'HEAD^{tree}'` on the release card before R2. For each
required step record the command, target, run ID, exit code and passed,
failed and ignored counts. Upload the actual test report with
`terrarium test push`, linking the release card, version label, commit and
branch. Attach the full log and expected scenario list for that version.

A2. Read the linked reports with `terrarium test ls --card <release-card>`
and `terrarium test show <run-id>`. Verify the recorded commit and tree for
each R2 step. Check that a single run covered all seven pre-release scenarios
or the entire suite for a full release. Never combine partial reruns.
Check every result against R3, including any scenario waivers.

For a pre-release, state in the release notes or release record that
`just ci::hv-gate` and the whole e2e suite did not run on this commit.
Name any known failures in either. If a manual run took place on this
commit, report its result and identify which checks remained unrun.

A3. Prepare the main merge locally without pushing. Compare
`git rev-parse 'HEAD^{tree}'` with `git rev-parse '<tested-commit>^{tree}'`.
Require equality and verify the tested commit is the release commit being
merged. If they differ, test the new candidate tree before publishing. Record
the final merge SHA and both tree hashes on the release card. Never stamp or
edit source files between this comparison and the merge.

## Build and publish a version (not on GitHub)

GitHub builds, signs and publishes no version (operator, 2026-11-22, card 423).
A trailer on a commit starts nothing. Build the version on helios in the
`vmlab-build` container. The overseer signs it before upload.

After each merge into `main`, the factory runs `just docs-deploy` on helios
from the merged checkout with `CLOUDFLARE_API_TOKEN` and
`CLOUDFLARE_ACCOUNT_ID` in the environment. The recipe uses Cargo to install
the pinned wcl, builds the site and manual, stages `install.sh` and `install.ps1` at the root
and uses npx to run pinned Wrangler for Cloudflare Pages project `vmlab`.
Run `python3 scripts/test_docs_deploy.py` to build with a stand-in upload.

Before each release, review the WSL MSI, Ubuntu WSL image and cosign pins
in `install.ps1`. Check that each URL still works and the SHA-256 matches
the publisher's file. Check the Microsoft signature on the MSI and that the
Ubuntu image still receives security updates. Keep the cosign version and
digest in sync with `scripts/install-cosign.sh`. Run `just ci::windows-install-test`
and `just ci::release-dry-run` before cutting the version.

The site can deploy before the release. Keep the Windows instructions
conditional on both the system archive and Windows command appearing in the
same release's `SHA256SUMS`. Until then point readers to `install.sh` inside
WSL. After upload, check both names in the published list and try the manual's
PowerShell line in a fresh Windows 11 VM with nested virtualisation. Keep
`-Pre` until a full release has both files. Check `vmlab doctor` after setup.

B1. Build. In a clean full checkout of the release commit, with the tags
fetched, as the account that owns the checkout:

```sh
just release::version --pre-release --bump patch
just release::local --pre-release --bump patch --signing none    # or --release, or --bump minor|major
```

The version card checks the printed version before building, prepares the
notes and hands the directory and commit to the overseer. Leave signing
status out of the notes. The overseer signs and uploads every release.
Card agents never seek or receive the release key.

The build runs `scripts/release-local.sh`. The version comes from
`scripts/release-version.sh` with the kind and the bump of the command line
(`just release::version --pre-release --bump patch` prints it and builds
nothing). Without `--bump` the commit subjects since the last `v*` tag decide.
`--release` after an alpha promotes that alpha. The build is
`build/run.sh build/dist.sh <version>` in the container. The result is the
release directory `target/release-local/v<version>/` (or `--out DIR`):

| File | What |
| --- | --- |
| `vmlab-<version>-linux-x86_64` | the CLI |
| `vmlab-fastpath-<version>-linux-x86_64` | the fast-path helper |
| `vmlab-port-<version>-linux-x86_64` | the port service of server mode (unfinished) |
| `vmlab-windows-<version>-x86_64.exe` | Windows command for WSL 2. The cosign signature covers its checksum. There is no Authenticode signature. |
| `vmlab-guest-<version>.tar.gz`, `.sha256` | the strict guest bundle |
| `vmlab-hv-<version>-linux-x86_64.tar.gz`, `.sha256` | the hypervisor bundle |
| `vmlab-system-<version>.tar.gz`, `.sha256` | The systemd user unit. Its presence in signed `SHA256SUMS` selects the machine install. |
| `provenance.json` | SLSA v1 statement. The builder id names the host and the commit (`.../scripts/release-local.sh@<commit>#host=helios`). `startedOn` records UTC just before the image build. |
| `SHA256SUMS` | the seven assets and `provenance.json` |
| `SHA256SUMS.key.bundle` | added by the overseer after the build, the signature of `SHA256SUMS`, made by cosign in the container |

The command ends with a check: every asset is there and not empty,
`SHA256SUMS` and `provenance.json` describe the files, and the CLI reports the
version. `just release::verify <dir>` runs the check again, and checks a
`SHA256SUMS.key.bundle` too. The command refuses
a checkout with uncommitted changes to tracked files, a checkout with an
untracked file that the committed `.gitignore` files do not ignore (an exclude
in `.git/info/exclude`, in your own git configuration or in an untracked
`.gitignore` does not count), a checkout with anything in `.ci-cache/` (what
an earlier build or check in that checkout left: remove the directory, or run
checks with `VMLAB_TARGET_ROOT` set), and a version whose tag exists locally.
Before building a publishable version, it also checks the exact tag over Git
HTTPS on GitHub (`VMLAB_RELEASE_REPO`, default `VMLabDev/vmlab`). A match or
a failed lookup stops the build. Use the same repository for publishing.
The check does not reserve the tag. Version `0.0.0-dry-run` skips the remote
lookup. The build uploads nothing. Start it like every heavy run on helios.

The command rebuilds the `vmlab-build` image first, so the image has the
toolchains that the commit pins. It takes the id of the image that this build
made, and starts every container of the release by that id: the build
containers and the cosign container. `provenance.json` holds the same id as
`buildImage`. The tag `vmlab-build` is one name for the whole docker host, and
a build of another checkout can move it while the release runs. That changes
nothing for the release. `--image-as-is` skips the rebuild and takes the image
that the tag names at that moment. It is for the version `0.0.0-dry-run`
only, and the command refuses it for every other version.
The hypervisor bundle takes its virglrenderer from a build of the same run,
not from `.ci-cache/`.
A change of `scripts/guest-toolchains.sh` rebuilds every layer of the image
(about 10 GiB). Every release build is a cold build: the command gives its
containers new docker volumes (`vmlab-release-<random>-*`, the cargo home and
the target dirs) and removes them when it ends, so no earlier build on the
host can leave sources or outputs for a release. A cold build of all assets
took 14 minutes on helios and
about 3 GiB of docker volumes, beside the caches in the checkout. Do not
start it with less than 15 GiB free: the disk is shared with the e2e runs.

B2. Sign, check the installer and publish. Complete R1 to R3 and A1 to A3
for the selected version kind, including the pre-release disclosure in A2
when applicable. The overseer runs `just release::sign <dir> key` with the
existing release key. The signing command alone needs the encrypted key
in `VMLAB_RELEASE_COSIGN_KEY` and its password in `COSIGN_PASSWORD` in the
environment. The overseer then runs `just release::verify <dir>`. Require
`SHA256SUMS.key.bundle` and the system archive in the signed manifest.

Run `just ci::install-accounts-test` for the installer fixtures. Check
the actual signed directory in a disposable systemd VM with cosign v2.6.1.
Serve the directory as `<base>/v<version>/`. Use the release commit's script
and replace the placeholders in
`sudo VMLAB_RELEASE_BASE_URL=<base> sh install.sh --version <version>`.
Keep signature verification enabled. Reboot and check both version commands
(`vmlab --version`, `vmlab-hv --version`), `vmlab doctor`, `vmlab daemon status`
and `getcap /usr/local/lib/vmlab/current/bin/vmlab-fastpath`. On a supported
filesystem expect CAP_BPF and CAP_NET_ADMIN without a prompt. Add another
account with `sh install.sh --user NAME`, check shared templates and separate
daemons after reboot, rerun the installer and check the capabilities again.
Exercise `--no-fastpath` and `--uninstall`. Check that removal takes both
programs and preserves shared templates when declined. Discard the VM.
Record commands, results and the tested commit on the version card.

Once the release commit is on GitHub `main` and its installer is deployed,
the overseer uploads the checked directory:

```sh
just release::publish target/release-local/v<version>
```

It checks the directory again and then runs exactly this, and nothing else
(`--print` shows it and uploads nothing):

```sh
gh release create v<version> --repo VMLabDev/vmlab --target <commit> \
  --title v<version> --generate-notes [--prerelease] \
  vmlab-<version>-linux-x86_64 vmlab-fastpath-<version>-linux-x86_64 \
  vmlab-port-<version>-linux-x86_64 \
  vmlab-windows-<version>-x86_64.exe \
  vmlab-guest-<version>.tar.gz vmlab-guest-<version>.tar.gz.sha256 \
  vmlab-hv-<version>-linux-x86_64.tar.gz vmlab-hv-<version>-linux-x86_64.tar.gz.sha256 \
  vmlab-system-<version>.tar.gz vmlab-system-<version>.tar.gz.sha256 \
  SHA256SUMS provenance.json SHA256SUMS.key.bundle
```

If generated notes would exceed GitHub's limit, use
`just release::publish <dir> --notes-file <file>`. This replaces
`--generate-notes` with `--notes-file <file>`. Both publication and
`--print` check that the file exists and contains 1 to 125000 UTF-8
characters before contacting GitHub.

`<commit>` is the commit in `provenance.json`. A version with a suffix gets
`--prerelease`. GitHub makes the tag at that commit. The command refuses the
version `0.0.0-dry-run`. Both publication and `--print` require a signature
by default. Never use `--allow-unsigned` for publication.

## Windows display driver

The guest bundle needs the signed display package: `vmlab-display.inf`,
`.dll`, `.cat` and `.cer`, `install.exe`, `install.ps1`, the three `ivshmem`
files and `PACKAGE.json`. Two steps make it. The container compiles the DLL
and the installer with Clang and lld (the former `vdisplay-build` job).
Windows makes the catalog and test-signs it with the pinned Inf2Cat and
SignTool (the former `vdisplay-sign` job on a GitHub Windows runner).

`just release::local` takes the package in one of three ways:

- `--display staged` (default): the package staged in
  `guest/vdisplay-windows/target/signed-package`, or in
  `VMLAB_VDISPLAY_PACKAGE_DIR` inside the checkout. `guest/package.sh` refuses
  it when a source file changed after signing. When no build input of
  `guest/vdisplay-windows` changed since a published release, stage the
  package of that release: `scripts/release-display-from.sh <tag> [checkout]`.
  Set `VMLAB_RELEASE_BASE_URL` to override the GitHub release download URL.
  The script ignores `BASE_URL`.
  It downloads the guest bundle of the release, verifies the signature of its
  `SHA256SUMS` with cosign the way `install.sh` does (an unsigned release is
  refused), and stages the package through `package.py`, which compares every
  build input that the package names with the checkout.
- `--display rebuild`: runs `guest/vdisplay-windows/rebuild.py --route container`
  first. That compiles in the container and signs in the Windows 11 build lab
  on the host. It needs a built vmlab CLI (`VMLAB_RELEASE_VMLAB`, default
  `target/debug/vmlab`), the Windows 11 `standard` template, the config-weave
  Windows binary, and disk space for the build VM and its toolchain.
- `--display unsigned`: compile only. For the version `0.0.0-dry-run` alone.
  The bundle has no catalog and no certificate. It proves the build, and it is
  never a release.

Which way to take: compare the build inputs with the last release that has a
signed package, `git diff --stat <tag> HEAD -- guest/vdisplay-windows`. The
build inputs are the files that `SOURCES` in `rebuild.py` lists (`README.md`
and `TESTING.md` are none). No change: stage the package of that release. A
change: `--display rebuild`. `0.49.0-alpha` (card 444) took the package of
`v0.48.0-alpha` this way, because the two differ in `README.md` only.

Still open: `--display rebuild` was never run on helios (cards 423 and 444).
Helios has the Windows 11 template. The account vmlab has no config-weave
Windows binary. It is the asset `config-weave-windows-x86_64.exe` of a release
of `github.com/Configweave/config-weave` (with a `SHA256SUMS`), or the output
of `just install` in that repo. vmlab looks for it in `config_weave_bin_dir`
of the host config, then `VMLAB_CONFIG_WEAVE_DIR`, then
its own build's `../config-weave` if present, then `~/.local/share/config-weave/bin`. The first version that changes a build
input of the driver needs one green `--display rebuild` before B1.

## Signing

v0.50 through v0.52 remain unsigned. v0.53.0-alpha was signed with the
existing release key. Every subsequent release uses the same signing
procedure in B2. The version card uses `--signing none` only for preparation.
The overseer signs the resulting checksum list. The committed public key
in `build/release-signing.pub` stays unchanged.

cosign runs in the `vmlab-build` container, never on the host (card 1021).
`build/Dockerfile` installs the pinned cosign through
`scripts/install-cosign.sh`, which downloads the binary of the sigstore
release and refuses one without the pinned sha256. `scripts/release-cosign.sh`
is the one place a release step starts cosign. `just release::local --signing
key`, `release::sign`, `release::verify`, `release::publish`, `release::keygen`
and `scripts/release-display-from.sh` all go through it. A step that finds an
image from before the cosign layer says so and names `just buildbox::image`.

`just release::verify <dir>` and publication both check that each archive's
`.sha256` file contains exactly its digest and filename on one line.
`just release::verify <dir>` checks the assets, `SHA256SUMS`,
`provenance.json`, and a `SHA256SUMS.key.bundle` with the committed public
half. `just release::publish` verifies the bundle again before the upload,
against the `SHA256SUMS` beside it and with the committed
`build/release-signing.pub` only. It refuses a bundle that a test key made or
that signs an earlier `SHA256SUMS`.

`install.sh` requires cosign v2.6.1 for signature verification.
`SHA256SUMS.key.bundle` is verified with `cosign verify-blob --key` against
`RELEASE_KEY`, a variable at the top of `install.sh`. That variable is the
switch, and it is on since card 1030 (2026-11-26): it holds the operator's
public key, the same text as `build/release-signing.pub`, and the installer
refuses a release that another key signed. With an empty variable the
installer trusts no key and refuses every key-signed release.
Both the installer and display package staging ignore legacy keyless
signatures from `ci.yml`. Use `--release-key FILE` with the installer to
test a local build signed with another key.

### Signing decision

The operator made these decisions on 2026-11-26 (card 1021).

- D1. A cosign key pair is the trust root for releases built outside GitHub.
- D2. The operator alone creates and safeguards the private key and its
  password. No agent generates, reads, prints or stores either secret.
- D3. Alpha releases may use signatures without a transparency log.
  Signing uploads nothing to Rekor. The cosign warning is expected.
- D4. For alpha releases, `install.sh` trusts one release key. A lost or
  leaked key requires a new pair and a new installer. Old installers will
  refuse releases signed with the replacement.

### Creating or replacing the release key

Use these steps for initial setup or replacement under D4. Routine
releases use the existing key and follow B1 and B2.

- K1. The operator runs `just release::keygen <dir>` at a trusted terminal
  outside any checkout and enters the password twice. The command creates
  encrypted `cosign.key` (0600) and public `cosign.pub` (0644) and refuses
  to overwrite a key. The operator created the current pair on 2026-11-26.
- K2. The operator arranges for the two environment variables in B2 to
  reach only the signing command. Never commit either secret or put its
  value on a command line.
- K3. Run `just release::trust <dir>/cosign.pub`. It refuses private keys,
  updates `build/release-signing.pub` and `RELEASE_KEY` in `install.sh`,
  and checks they match. Commit both files together as in card 1030.
  `just ci::release-dry-run` repeats the check with `release-trust.sh --check`.
- K4. Done for the current key. Deploy the updated `install.sh` to
  vmlab.io before publishing the first release signed with a new key.
- K5. Done for the current key with v0.53.0-alpha. The overseer signs
  and verifies the prepared directory as in B2 before uploading it.

## A new build machine

Prepare the build on Linux x86_64. Signing remains with the overseer.

- M1. docker, with the daemon running and the build account in the `docker`
  group. On the host also `git`, `just`, `python3` and coreutils. No Rust, no
  cross toolchain and no cosign: they are in the image. `gh` with a GitHub
  login is needed for `just release::publish` only, and that step can run on
  another machine with the release directory.
- M2. A full checkout of the release commit with the tags, owned by the build
  account: `git clone https://github.com/VMLabDev/vmlab && cd vmlab &&
  git checkout <commit>`. Not `--depth`: the version is counted from the last
  `v*` tag.
- M3. `just release::doctor none`. It prints one line per check (`ok`, `MISSING`, `note`), exits 1
  when something is missing, and changes nothing. It checks the host commands,
  docker, the image and its cosign, 15 GiB of free space, the checkout, the
  staged display package, the public key of the repo, and whether the signing
  variables in B2 are set. It never reads or prints their values. It warns about
  tracked changes and untracked files that the release build refuses.
- M4. The signed Windows display package, as on helios: see "Windows display
  driver" above. `scripts/release-display-from.sh <tag>` stages the package of
  a published release and needs the image for its cosign check, so run
  `just buildbox::image` before it on a machine without the image.
- M5. `just release::local --pre-release --bump patch --signing none` (B1).
  The first run builds the `vmlab-build` image (about 10 GiB and a long
  build). Then `just release::verify <dir>`, and hand off to the overseer for B2.

Nothing else moves. There is no key file, no cosign configuration and no
machine state to copy. `--builder NAME` or `VMLAB_RELEASE_BUILDER` names the
machine in `provenance.json` (default: its host name). `--display rebuild`
alone needs more on the machine: the Windows 11 build lab.

The offline `just ci::release-dry-run` tests cover the manifest, the
provenance, both signing ways through a cosign contract stub, what of the key
reaches an argument list, a message and a file (a docker stub), the recipes
`keygen`, `trust` and `doctor`, the installer's refusals and the upload
command. They prove no cryptography: card 1021 holds the proof with a real
cosign and a throwaway key, and card 1030 the proof that the committed
`install.sh` refuses a release signed by a throwaway key.
