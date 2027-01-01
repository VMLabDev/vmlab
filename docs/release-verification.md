# Release verification

The release manifest `SHA256SUMS` covers the CLI, the fast-path helper, the
guest bundle, the hypervisor bundle and `provenance.json`. By default,
`install.sh` requires `SHA256SUMS.key.bundle` signed with the release key.
The installer embeds the public key from `build/release-signing.pub`.
Unsigned releases and releases with only the legacy GitHub workflow
signature (`SHA256SUMS.bundle`) require the explicit opt-out below.

Install cosign v2.6.1 from a trusted source before using `install.sh`.
The installer requires this exact version for signature verification,
matching the build image. Hash verification requires `sha256sum`.

For an independently trusted source only, an explicit opt-out is available:

```sh
sh install.sh --insecure-skip-signature
# Equivalent: VMLAB_INSECURE_SKIP_SIGNATURE=1 sh install.sh
```

When the install for the whole machine is started with `sudo`, the variable has to be
given to root (`sudo VMLAB_INSECURE_SKIP_SIGNATURE=1 sh install.sh`), as `VMLAB_RELEASE_KEY`
too, and a file for `--release-key` must be one that only root can change.

This prints a warning and skips cosign signature authentication only. The
installer still downloads `SHA256SUMS` and verifies each asset digest before
using it. An attacker who replaces both an asset and its checksum can execute
malicious code with this option. Checksums alone do not authenticate a release.
Neither `--skip-checks` nor a missing cosign implicitly enables this opt-out.

To verify a manifest signed with the release key (in a checkout,
`just release::verify <dir>` does this with the cosign of the build
container):

```sh
cosign verify-blob --key build/release-signing.pub --bundle SHA256SUMS.key.bundle \
  --insecure-ignore-tlog=true SHA256SUMS
sha256sum --check SHA256SUMS
```

A key signature is in no transparency log, so that check is turned off and
cosign prints a warning about it. The key alone authenticates the manifest.

The provenance is a SLSA v1 statement. For a release built on the build host
it records the asset digests, the source commit, the build image, and a
builder id that names the host and the commit. For an older release it
records the workflow and the run URL. It is authenticated by inclusion in the
signed manifest. This is not a claim of hermetic or independently verified
builds, or a SLSA assurance level.

The private half of the release key is in no file of the build machine. The
signing step takes it and its password from two environment variables and
hands them to cosign in the build container through the environment of
`docker run`. `just release::trust <cosign.pub>` is the one command that puts
a public key into `build/release-signing.pub` and `install.sh`, and
`just ci::release-dry-run` fails when the two differ.

`just ci::release-dry-run` exercises manifest and provenance creation, both
signing ways, the key recipes, the installer refusal paths and the upload
command offline. Its cosign contract stub checks the arguments, but does not
prove cryptographic signing. No release or signing secret is available to
card-branch tests.
How a version is built and published: `docs/agents/release-gate.md`.
