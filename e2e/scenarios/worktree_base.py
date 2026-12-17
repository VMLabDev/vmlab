"""Move a frozen VM between checkouts with separate supervisors and stores."""

import json
import stat
import tempfile
from contextlib import ExitStack
from pathlib import Path

from harness import WORK

TEMPLATE = "x86_64/e2e-alpine@1.0.0"
MARK = "/root/e2e-frozen"


def backing(h, disk):
    info = h.run(["qemu-img", "info", "-U", "--output=json", str(disk)])
    return Path(json.loads(info.out)["full-backing-filename"])


def run(h):
    h.check("worktree.base", lambda: round_trip(h))


def round_trip(h):
    with h.lab("worktree-base") as source, tempfile.TemporaryDirectory(dir=WORK) as tmp:
        root = Path(tmp)
        main, linked = root / "main", root / "linked"
        base, template = root / "base.tar.zst", root / "template.tar.zst"
        h.run(["git", "init", "-q", "-b", "main"], cwd=source)
        h.run(["git", "add", "vmlab.wcl"], cwd=source)
        h.run(["git", "-c", "user.name=e2e", "-c", "user.email=e2e@vmlab.invalid",
               "commit", "-qm", "lab"], cwd=source)
        h.run(["git", "clone", "-q", str(source), str(main)])

        # Only check the guest marker by exit status. The harness logs stdout.
        h.vmlab("up", "--wait", cwd=source, timeout=900)
        h.vmlab("exec", "vm01", "--", "touch", MARK, cwd=source)
        h.vmlab("down", cwd=source)
        h.vmlab("snapshot", "create", "base", cwd=source)
        h.vmlab("worktree", "freeze", "base", cwd=source)
        exported = h.vmlab("worktree", "export", str(base), cwd=source)
        assert stat.S_IMODE(base.stat().st_mode) == 0o600, "base must be private"
        assert "secrets" in exported.text, "missing D6 warning"

        (root / "run").mkdir(mode=0o700)
        env = {
            "XDG_RUNTIME_DIR": str(root / "run"),
            "XDG_CONFIG_HOME": str(root / "config"),
            "XDG_STATE_HOME": str(root / "state"),
            "XDG_DATA_HOME": str(root / "data"),
            "XDG_CACHE_HOME": str(root / "cache"),
        }

        def dest(*args, cwd=main, **kw):
            return h.vmlab(*args, cwd=cwd, env=env, **kw)

        with ExitStack() as cleanup:
            # Release the linked disk before destroying the main freeze.
            cleanup.callback(dest, "daemon", "stop")
            cleanup.callback(dest, "destroy", check=False)

            # K5 must fail before installing anything, then allow a retry.
            missing = dest("worktree", "import", str(base), check=False)
            assert missing.code != 0 and TEMPLATE in missing.text and "vmlab template import" in missing.text, (
                "empty store did not report the missing template and remedy"
            )
            assert not (main / ".vmlab/worktree.json").exists()
            h.vmlab("template", "export", TEMPLATE, str(template), cwd=source)
            dest("template", "import", str(template))
            dest("worktree", "import", str(base))
            generations = json.loads(dest("worktree", "status", "--json").out)["generations"]
            assert len(generations) == 1, "expected only the imported generation"
            generation = generations[0]
            assert generation["generation"] == 1 and generation["imported"] and generation["snapshot"] == "base"
            frozen = main / ".vmlab/freeze/1/vm01/disk0.qcow2"
            assert backing(h, frozen) == root / "data/vmlab/templates/x86_64/e2e-alpine/1.0.0/disk.qcow2"

            def boot(lab):
                dest("up", "--wait", cwd=lab, timeout=900)
                assert backing(h, lab / ".vmlab/vms/vm01/disk0.qcow2") == frozen
                dest("exec", "vm01", "--", "/bin/sh", "-ec",
                     f"test -f {MARK} && test ! -f {MARK}.local", cwd=lab)

            boot(main)
            # A clone must see the freeze even after the main overlay changes.
            dest("exec", "vm01", "--", "touch", f"{MARK}.local")
            h.run(["git", "worktree", "add", "-q", "-b", "feat", str(linked)], cwd=main)
            cleanup.callback(dest, "destroy", cwd=linked, check=False)
            boot(linked)
