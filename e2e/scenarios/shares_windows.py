"""SMB shares in a Windows guest that has no `login {}` (PRD §7.5).

The agent stores the credential of the gateway in SYSTEM's Credential Manager
and maps the shares as SYSTEM with no password on a command line. The lab is a
new clone of Windows Server 2025, whose store holds nothing from an earlier
run. The template is copied from `VMLAB_E2E_LEGACY_STORE`, as the legacy
guests are.
"""

from harness import ScenarioFailed
from scenarios.legacy import stage_template

M = "win"
TEMPLATE = "x86_64/windows-server-2025/26100.1742.9"
# Guest path of each share's file, and what the host wrote into it.
FILES = {r"C:\repo\marker.txt": "host-folder-2546", r"S:\marker.txt": "host-drive-2546"}
# The mount steps of a share give up five minutes after their first attempt.
RETRY_WINDOW = 330


def system(h, lab, *argv: str, check: bool = True):
    return h.vmlab("exec", "--user", "SYSTEM", M, "--", *argv, cwd=lab, check=check, timeout=180)


def read(h, lab, path: str) -> str:
    r = system(h, lab, "cmd.exe", "/c", "type", path, check=False)
    return r.out.strip() if r.code == 0 else ""


def system_mounts(h, lab) -> None:
    h.vmlab("up", cwd=lab, timeout=5400)
    h.wait_ready(lab, M, timeout=900)
    who = system(h, lab, "whoami").out.strip().lower()
    if who != r"nt authority\system":
        raise ScenarioFailed(f"the reads run as {who}, not as SYSTEM")
    for path, want in FILES.items():
        try:
            h.wait_until(lambda: read(h, lab, path) == want, timeout=RETRY_WINDOW, interval=5,
                         what=f"SYSTEM to read the host's file through {path}")
        except ScenarioFailed:
            # The reason of the failed mount goes to the log of the run.
            h.vmlab("logs", "--output", "jsonl", "--lines", "200", cwd=lab, check=False)
            raise


def run(h):
    feature = "share.smb.windows"
    try:
        stage_template(h, TEMPLATE)
    except ScenarioFailed as error:
        h.ok(feature, False, str(error))
        return
    with h.lab("shares-windows") as lab:
        h.check(feature, lambda: system_mounts(h, lab),
                "SYSTEM reads a host file through a folder target and a drive letter target")
