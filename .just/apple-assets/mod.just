# The Apple files of hv/apple-assets/MANIFEST.toml, fetched by the user on
# their own machine (PRD §22.9, operator decision MD7). The files go to
# hv/apple-assets/ of the checkout, or to the directory in VMLAB_APPLE_ASSETS
# when it is set. Every recipe refuses to run when CI is set, and no workflow
# or gate recipe calls one (rule C2, checked by `just ci::apple-assets`).
# The work is scripts/apple_assets_fetch.py.

set working-directory := '../..'

[default, private]
main:
	@just --list apple-assets

# Download a manifest file from Apple (default: the macOS 13.5 restore image), resuming, checking size and SHA-1, read-only after
[group('apple-assets')]
fetch name='restore-image':
	@python3 scripts/apple_assets_fetch.py fetch {{quote(name)}}

# Check a manifest file already in the asset directory (downloaded another way) against its size and digests
[group('apple-assets')]
verify name='restore-image':
	@python3 scripts/apple_assets_fetch.py verify {{quote(name)}}

# Link the manifest path of this checkout to the file in VMLAB_APPLE_ASSETS (several checkouts, one download)
[group('apple-assets')]
link name='restore-image':
	@python3 scripts/apple_assets_fetch.py link {{quote(name)}}
