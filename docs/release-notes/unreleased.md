# Unreleased

- On Windows 11 x86_64, the PowerShell installer sets up WSL 2 and installs a matching `vmlab` command for PowerShell and cmd. It can upgrade an existing distribution, update both programs or remove the command.
- WSL keeps running while lab machines run. `vmlab status` warns about forwarded ports already in use on Windows.
- On WSL, `vmlab doctor` warns when the distribution has gone more than 30 days without an update.
- `vmlab template uses --scan` keeps moved templates protected if any disk chain is incomplete. Unreadable folders produce warnings and still allow confirmation.
- `vmlab account upgrade` no longer counts unrelated commands that mention lab socket paths as running machines.
- Snapshot restore now suggests checking the network fast path when the machine description differs from the saved one.
- Server mode handles concurrent writes and folder renames without losing track of open files.
