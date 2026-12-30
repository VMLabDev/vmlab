#!/usr/bin/env python3
"""The throwaway disk of one macos-m1 test boot, in the memory of the host (card #3053).

A flush of the guest waits for the sync of its disk image, and in /home that waits for the writes of other jobs. Slow
flushes in a row end a boot with the panic S40 (card #3047). A sync in /dev/shm waits for no disk.

  macos-m1-disk.py --card NUMBER --boot NAME --from BASE --work DIR COMMAND [ARGUMENT...]

copies BASE, runs COMMAND with the path of the copy in the environment variable DISK, removes the copy when COMMAND ends
or this script is stopped, and exits with the code of COMMAND. COMMAND must stay until the boot is over: a process that
it leaves behind with the copy open is stopped.

When BASE is X.img and X.sep-state is beside it, what the security chip keeps for the disk, a copy of that file with mode
600 is beside the copy of the disk. Its path is in SEP_STATE, for the field apple_sep_state of the machine, also when
BASE has none: vmlab-hv then makes it. It is removed with the copy, so a COMMAND that keeps the disk keeps both. Logs and frames belong in the work folder, never beside the copy.

The copy goes into /dev/shm/vmlab-m1 when 90 GB of memory are available, /dev/shm has room for the whole disk, and fewer
than two copies are there, of all cards together. Else it goes into DIR, sharing the blocks of BASE where the file system
can, and the script says why.

A copy belongs to one of two slots, each with a lock file. This script and COMMAND hold the lock. A copy that a killed run
left is removed by the next run, once the lock of its slot is free and no process has the copy open.

The copy holds files that Apple licenses (C2): the folder has mode 700, and nothing from it goes into a log, a cache or
CI.
"""

import argparse
import contextlib
import errno
import fcntl
import os
from pathlib import Path
import re
import signal
import stat
import subprocess
import sys
import time

FOLDER = Path("/dev/shm/vmlab-m1")
SLOTS = 2
# The Optic build container of helios may use 64 GiB, and a copy takes about 22 GB.
MEMORY = 90 * 10**9
MEMINFO = Path("/proc/meminfo")
# Seconds that the processes of a boot have to end after SIGTERM, and then after SIGKILL.
PATIENCE = 30.0


class Stopped(Exception):
    """A signal asked this script to end."""


def say(text):
    print(f"macos-m1-disk: {text}", file=sys.stderr, flush=True)


def available():
    """The bytes of memory that the kernel says are available."""
    return int(re.search(r"^MemAvailable:\s+(\d+) kB$", MEMINFO.read_text(), re.M).group(1)) * 1024


def in_use(path):
    """Whether a process has `path` open or mapped: the kernel gives a write lease only on a file that nobody has. An
    error of another kind counts as in use."""
    try:
        file = os.open(path, os.O_RDWR | os.O_NOFOLLOW)
    except FileNotFoundError:
        return False
    try:
        fcntl.fcntl(file, fcntl.F_SETLEASE, fcntl.F_WRLCK)
        fcntl.fcntl(file, fcntl.F_SETLEASE, fcntl.F_UNLCK)
        return False
    except OSError as error:
        if error.errno != errno.EAGAIN:
            say(f"cannot tell if a copy is in use: {error.strerror}")
        return True
    finally:
        os.close(file)


def private_folder():
    """Make FOLDER, or say why it cannot be used. /dev/shm is open to every user, so what is there is checked."""
    with contextlib.suppress(FileExistsError):
        FOLDER.mkdir(mode=0o700)
    found = FOLDER.lstat()
    if not stat.S_ISDIR(found.st_mode) or found.st_uid != os.getuid() or stat.S_IMODE(found.st_mode) != 0o700:
        return f"{FOLDER} is not a folder of this account with mode 700"
    return None


def open_lock(name):
    return os.open(FOLDER / name, os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW, 0o600)


def take_slot():
    """Remove what killed runs left, and take a free slot: its number and the file that holds its lock, or None."""
    taken = None
    for number in range(SLOTS):
        held = open_lock(f"slot-{number}.lock")
        try:
            fcntl.flock(held, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            os.close(held)
            continue
        busy = False
        for left in FOLDER.glob(f"*.{number}.img"):
            if in_use(left):
                busy = True
            else:
                remove(left)
                say(f"removed {left.name}, which a killed run left")
        if busy or taken:
            os.close(held)
        else:
            taken = (number, held)
    return taken


def sep_state(disk):
    """Where the state of the security chip for `disk` is."""
    return disk.with_suffix(".sep-state")


def remove(disk):
    disk.unlink(missing_ok=True)
    sep_state(disk).unlink(missing_ok=True)


def copy_state(source, target):
    """Copy the state of the disk `source`, if it has one, beside the disk `target`. A file that is there already was
    left by a killed run and goes away."""
    sep_state(target).unlink(missing_ok=True)
    if sep_state(source).exists():
        with open(os.open(sep_state(target), os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600), "wb") as state:
            state.write(sep_state(source).read_bytes())


def copy(source, target, *how):
    """A copy of `source` that is not there after a failure. `target` must not exist."""
    os.close(os.open(target, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600))
    try:
        subprocess.run(["cp", *how, "--", source, target], check=True)
    except BaseException:
        target.unlink(missing_ok=True)
        raise


def copy_to_memory(source, name):
    """Copy `source` into FOLDER: the copy and the file that holds the lock of its slot, or None and the reason. One
    script at a time checks and copies, so that the memory of one copy is taken before the next one is checked."""
    if why := private_folder():
        return None, why
    admission = open_lock("admission.lock")
    try:
        fcntl.flock(admission, fcntl.LOCK_EX)
        slot = take_slot()
        if slot is None:
            return None, f"{SLOTS} copies are there"
        number, held = slot
        try:
            memory, room = available(), os.statvfs(FOLDER)
            room = room.f_bavail * room.f_frsize
            if memory < MEMORY:
                why = f"{memory / 1e9:.1f} GB of memory are available, and {MEMORY / 1e9:.0f} GB are needed"
            elif room < source.stat().st_size:
                why = f"{FOLDER.parent} has room for {room / 1e9:.1f} GB, and the disk has {source.stat().st_size / 1e9:.1f} GB"
            else:
                target = FOLDER / f"{name}.{number}.img"
                started = time.monotonic()
                copy(source, target, "--sparse=always", "--reflink=never")
                say(f"the disk is in {FOLDER}, slot {number}, copied in {time.monotonic() - started:.0f} s, "
                    f"{memory / 1e9:.1f} GB of memory available before")
                return (target, held), None
        except subprocess.CalledProcessError:
            why = f"the copy into {FOLDER} failed"
        except BaseException:
            os.close(held)
            raise
        os.close(held)
        return None, why
    finally:
        os.close(admission)


def end(child, target):
    """Stop what still runs of the boot, and say if a process has the copy open after that."""
    for number in (signal.SIGTERM, signal.SIGKILL):
        if child.poll() is not None and not in_use(target):
            return False
        with contextlib.suppress(ProcessLookupError):
            os.killpg(child.pid, number)
        until = time.monotonic() + PATIENCE
        while time.monotonic() < until and (child.poll() is None or in_use(target)):
            time.sleep(0.05)
    return in_use(target)


def run(args):
    name = f"{args.card}-{args.boot}"
    place, why = copy_to_memory(args.source, name)
    if place:
        target, held = place
    else:
        target, held = args.work / f"{name}.img", None
        say(f"the disk is in the work folder {args.work}: {why}")
        copy(args.source, target, "--reflink=auto")
    child, code, left = None, 1, False
    try:
        copy_state(args.source, target)
        places = {"DISK": str(target), "SEP_STATE": str(sep_state(target))}
        child = subprocess.Popen(args.command, env={**os.environ, **places}, start_new_session=True,
                                 pass_fds=[] if held is None else [held])
        code = child.wait()
        code = 128 - code if code < 0 else code
    finally:
        for number in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
            signal.signal(number, signal.SIG_IGN)
        left = child is not None and end(child, target)
        if left:
            say(f"a process still has {target.name} open: the copy stays, and a later run removes it")
        else:
            remove(target)
        if held is not None:
            fcntl.flock(held, fcntl.LOCK_UN)
            os.close(held)
    return 1 if left else code


def main(words=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--card", required=True, help="the number of the card")
    parser.add_argument("--boot", required=True, help="the name of the boot")
    parser.add_argument("--from", required=True, type=Path, dest="source", metavar="BASE", help="the base disk")
    parser.add_argument("--work", required=True, type=Path, help="the folder of the copy when memory is not possible")
    parser.add_argument("command", nargs=argparse.REMAINDER, metavar="COMMAND")
    args = parser.parse_args(words)
    if not re.fullmatch(r"[0-9]+", args.card) or not re.fullmatch(r"[A-Za-z0-9_-]+", args.boot):
        parser.error("the card is a number, and the name of the boot has letters, digits, - and _ only")
    if args.command[:1] == ["--"]:
        args.command = args.command[1:]
    if not args.command:
        parser.error("no command is given")
    if not args.source.is_file() or not args.work.is_dir():
        parser.error("the base disk or the work folder is not there")

    def stop(number, _frame):
        raise Stopped(number)

    for number in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(number, stop)
    try:
        return run(args)
    except Stopped as stopped:
        return 128 + stopped.args[0]


if __name__ == "__main__":
    sys.exit(main())
