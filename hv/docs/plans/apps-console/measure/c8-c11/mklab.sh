#!/bin/bash
# card 1441: mklab.sh <dir> <std|w3d> <nogpu|gpu>: the lab of e2e/labs/apps-windows,
# on the standard or the win3d variant, with or without gpu { mode = "vulkan" } on AMD1.
set -eu
dir=$1; variant=$2; gpu=$3
case "$dir" in ""|/) echo "bad dir" >&2; exit 2;; esac
mkdir -p "$dir/scripts"
[ -n "$dir" ] && [ -d "$dir" ] || exit 1
cp /src/e2e/labs/apps-windows/e2eapp.ps1 "$dir/"
cp /src/e2e/labs/apps-windows/scripts/account.ws "$dir/scripts/"
case "$variant" in std) tv=standard;; w3d) tv=win3d;; *) exit 2;; esac
g=""
[ "$gpu" = gpu ] && g='    gpu {
      mode     = "vulkan"
      host_gpu = "AMD1"
    }'
cat > "$dir/vmlab.wcl" <<W
import <vmlab.wcl>

// card 1441: the lab of e2e/labs/apps-windows on the $tv variant ($gpu).
lab "c1441-$variant" {
  vm "win" {
    template      = "x86_64/windows-11@26100.1742.11#$tv"
    cpus          = 4
    memory        = 8GiB
    secure_boot   = false
    window_device = true
$g
    login "dev" {
      user      = "dev"
      password  = "E2e-console-1!"
      autologon = true
    }
    provision "scripts/account.ws" { }
  }
}
W
