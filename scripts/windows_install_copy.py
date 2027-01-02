"""Makes the copies of install.ps1 and install.sh that a test in a Windows VM runs.

The scripts that are published have no switch for a test, so a test changes a copy: the
addresses, the release key, and what `--go-on-without-kvm` and `--break-at` say. Each change
must find its place exactly one time, or this stops.

  python3 scripts/windows_install_copy.py --out DIR --site http://10.0.0.2 \
      --releases http://10.0.0.2/rel --key cosign.pub [--go-on-without-kvm] \
      [--break-at STEP] [--mirror http://10.0.0.2/dl]

`--break-at` ends the script without a word at the line `# step: STEP`, as a closed window or a
loss of power does. `--go-on-without-kvm` is for a VM that gives WSL no nested virtualization.
"""

import argparse
import pathlib
import re

ROOT = pathlib.Path(__file__).resolve().parent.parent


def once(text: str, old: str, new: str) -> str:
    if text.count(old) != 1:
        raise SystemExit(f"windows_install_copy: {text.count(old)} places and not one for: {old}")
    return text.replace(old, new)


def steps(text: str) -> dict[str, bool]:
    """Each step with whether it is in the part that Linux runs."""
    linux = text.index("function Get-RootScript"), text.index("function Install-Inside")
    found = re.finditer(r"^ *# step: (\w+)$", text, re.M)
    return {match[1]: linux[0] < match.start() < linux[1] for match in found}


def windows(text: str, site: str, releases: str, go_on: bool = False, break_at: str = "", mirror: str = "") -> str:
    if break_at:
        where = steps(text)
        if break_at not in where:
            raise SystemExit(f"windows_install_copy: no step {break_at}. There are: {', '.join(where)}")
        end = "kill -9 $$" if where[break_at] else "[Diagnostics.Process]::GetCurrentProcess().Kill()"
        text = once(text, f"# step: {break_at}\n", end + "\n")
    text = once(text, "$site = 'https://vmlab.io'", f"$site = '{site}'")
    text = once(text, '$releases = "https://github.com/$repo/releases/download"', f"$releases = '{releases}'")
    if go_on:
        text = once(text, "if ($target.Inside.kvm) { return }", "return")
    if mirror:
        for name in ("wslUrl", "ubuntuUrl", "cosignUrl"):
            text, count = re.subn(rf"(\${name} = ')https://[^']*/([^'/]+')", rf"\g<1>{mirror}/\2", text)
            if count != 1:
                raise SystemExit(f"windows_install_copy: no address {name}")
    return text


def linux(text: str, key: str) -> str:
    text, count = re.subn(r"^RELEASE_KEY='[^']*'$", lambda _: f"RELEASE_KEY='{key.strip()}'", text, flags=re.M)
    if count != 1:
        raise SystemExit("windows_install_copy: no RELEASE_KEY in install.sh")
    return text


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--out", type=pathlib.Path, required=True)
    parser.add_argument("--site", required=True)
    parser.add_argument("--releases", required=True)
    parser.add_argument("--key", type=pathlib.Path, required=True)
    parser.add_argument("--go-on-without-kvm", action="store_true")
    parser.add_argument("--break-at", default="")
    parser.add_argument("--mirror", default="")
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    script = windows((ROOT / "install.ps1").read_text("ascii"), args.site, args.releases, args.go_on_without_kvm,
                     args.break_at, args.mirror)
    (args.out / "install.ps1").write_text(script, "ascii")
    (args.out / "install.sh").write_text(linux((ROOT / "install.sh").read_text(), args.key.read_text()))


if __name__ == "__main__":
    main()
