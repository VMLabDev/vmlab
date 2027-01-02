#!/usr/bin/env bash
set -eu

: "${CLOUDFLARE_API_TOKEN:?CLOUDFLARE_API_TOKEN is required}"
: "${CLOUDFLARE_ACCOUNT_ID:?CLOUDFLARE_ACCOUNT_ID is required}"

# Keep credentials out of the tool installation and the site build.
export -n CLOUDFLARE_API_TOKEN CLOUDFLARE_ACCOUNT_ID
commit=$(git rev-parse HEAD)
bash scripts/docs-build-pinned.sh
cp install.sh install.ps1 docs/_site/

# Wrangler errors can include the account URL.
export CLOUDFLARE_API_TOKEN CLOUDFLARE_ACCOUNT_ID
if ! npx --yes wrangler@4.177.0 pages deploy docs/_site --project-name vmlab \
    --branch main --commit-hash "$commit" >/dev/null 2>&1; then
    echo 'docs-deploy: Cloudflare Pages upload failed' >&2
    exit 1
fi
echo "Published $commit to vmlab.io"
