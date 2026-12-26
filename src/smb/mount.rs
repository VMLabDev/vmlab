//! Guest-side mount command generation (PRD §7.5 "Guest mounting").
//!
//! These functions only *build* command strings. The daemon executes them in
//! the guest via the vmlab guest agent, or — for XP/2003 guests with no
//! agent — drives them through the screen-automation keystroke surface
//! (§10.3). Nothing here touches a guest.
//!
//! Each builder returns `(program, args)` so callers can hand them straight to
//! an exec-style agent without re-quoting.

use std::net::Ipv4Addr;

/// The exit code the Linux mount step refuses with: the guest has neither
/// `mount.cifs` nor the vmlab agent's own mount, so another attempt cannot
/// mount anything.
pub const NO_CIFS_HELPER_EXIT: i32 = 127;

/// The Linux mount step's script. The password arrives on stdin and never
/// on an argv: `mount.cifs` reads it on `PASSWD_FD`, and a guest without
/// cifs-utils (busybox or util-linux `mount` take it only in `-o`) has the
/// agent pass it to mount(2) itself (`vmlab-agent --smb-mount`).
const LINUX_MOUNT_SCRIPT: &str = r#"set -eu
if command -v mount.cifs >/dev/null 2>&1; then
    PASSWD_FD=3 exec mount.cifs "$@" 3<&0
fi
agent=/usr/local/lib/vmlab/vmlab-agent
if [ ! -x "$agent" ]; then
    echo "the guest has no mount.cifs and no $agent: install cifs-utils" >&2
    exit 127
fi
exec "$agent" --smb-mount "$@""#;

/// Build a Linux CIFS mount invocation for a share: [`LINUX_MOUNT_SCRIPT`]
/// with the arguments of `mount.cifs`. The password goes on the step's stdin.
/// `vers` is `1.0` for smb1 (NT1/CIFS) guests, else `3.0` (the modern SMB2/3
/// dialect every supported guest negotiates).
///
/// Note on uid/gid: kernel CIFS maps all files to the mounting uid/gid by
/// default unless the server advertises Unix extensions. [`super::config`]
/// disables them for SMB1 and SMB3. Callers that need a specific owner should
/// append `uid=<n>,gid=<n>` (and optionally `file_mode=`/`dir_mode=`) to the
/// `-o` list; we keep the baseline minimal and let the provision layer extend
/// it if a guest needs non-root ownership.
pub fn linux_mount_cmd(
    gateway: Ipv4Addr,
    share: &str,
    guest_path: &str,
    user: &str,
    readonly: bool,
    smb1: bool,
) -> (String, Vec<String>) {
    let vers = if smb1 { "1.0" } else { "3.0" };
    let mut opts = format!("username={user},vers={vers}");
    if readonly {
        opts.push_str(",ro");
    }
    let args = vec![
        "-c".to_string(),
        LINUX_MOUNT_SCRIPT.into(),
        "mount".into(),
        format!("//{gateway}/{share}"),
        guest_path.to_string(),
        "-o".to_string(),
        opts,
    ];
    ("/bin/sh".to_string(), args)
}

/// Build a macOS `mount_smbfs` invocation for a share.
///
/// mount_smbfs prompts on its controlling terminal. Expect supplies a
/// private pty and sends stdin only after the prompt. Keep guest paths
/// out of both interpreters' source and suppress terminal echoes.
///
/// macOS serves an SMB mount to the account that mounted it and to root, and
/// refuses every other account whatever the modes say. So the agent, which is
/// root, mounts as the user of the machine: who is at the screen, or else the
/// first account that is not one of the system's. That account must own the
/// mount point. A folder with files of another owner is not given away: the
/// share is then mounted as root, for root alone.
pub fn macos_mount_cmd(
    gateway: Ipv4Addr,
    share: &str,
    guest_path: &str,
    user: &str,
    readonly: bool,
) -> (String, Vec<String>) {
    let script = r#"set -eu
export VMLAB_URL="$1" VMLAB_PATH="$2" VMLAB_RO="$3" VMLAB_ACCOUNT=root
user=$(/usr/bin/stat -f %Su /dev/console)
if [ "$(/usr/bin/id -u "$user")" -lt 501 ]; then
    user=$(/usr/bin/dscl . -list /Users UniqueID | /usr/bin/sort -n -k 2 |
        /usr/bin/awk '$2 >= 501 { print $1; exit }')
fi
if [ -n "$user" ]; then
    if [ "$(/usr/bin/stat -f %Su "$2")" = "$user" ]; then
        VMLAB_ACCOUNT=$user
    elif [ -z "$(/bin/ls -A "$2")" ]; then
        /usr/sbin/chown "$user" "$2"
        VMLAB_ACCOUNT=$user
    fi
fi
exec /usr/bin/expect -c '
    log_user 0
    set timeout 25
    if {[gets stdin password] <= 0} { exit 1 }
    set options {}
    if {$env(VMLAB_RO) == 1} { set options {-o rdonly} }
    spawn -noecho /usr/bin/sudo -n -u $env(VMLAB_ACCOUNT) /sbin/mount_smbfs {*}$options $env(VMLAB_URL) $env(VMLAB_PATH)
    expect {
        -nocase -re {password[^:]*:} { send -- "$password\r"; unset password }
        timeout { exit 1 }
        eof { exit 1 }
    }
    expect {
        eof {}
        timeout { exit 1 }
    }
    set result [wait]
    if {[llength $result] != 4 || [lindex $result 2] != 0} { exit 1 }
    exit [lindex $result 3]
'"#;
    let args = vec![
        "-c".into(),
        script.into(),
        "mount_smbfs".into(),
        format!(
            "//{}@{gateway}/{}",
            url_component(user),
            url_component(share)
        ),
        guest_path.into(),
        u8::from(readonly).to_string(),
    ];
    ("/bin/sh".into(), args)
}

/// `s` percent-encoded for one component of an `smb://` URL: everything but
/// the RFC 3986 unreserved characters.
pub(super) fn url_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Whether a Windows `guest` target is a bare drive letter (`X:` or `X:\`)
/// rather than a folder path. Matches `^[A-Za-z]:\\?$`.
pub fn is_drive_letter(target: &str) -> bool {
    let b = target.as_bytes();
    match b.len() {
        2 => b[0].is_ascii_alphabetic() && b[1] == b':',
        3 => b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\',
        _ => false,
    }
}

/// One Windows guest command, and the exit code (if any) that means retrying
/// it cannot help.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsMountCmd {
    pub program: String,
    pub args: Vec<String>,
    /// The exit code with which this command refuses rather than fails.
    pub refused_exit: Option<i32>,
}

/// The exit code the folder-link step refuses with: the folder path exists
/// and is not a link vmlab made, so replacing it could destroy user data.
pub const LINK_REFUSED_EXIT: i32 = 64;

/// The exit code the SMB client step refuses with: the guest's Workstation
/// service is disabled, so it will never start however long vmlab waits.
pub const CLIENT_DISABLED_EXIT: i32 = 65;

/// What the SMB client step says while the Workstation service has not
/// started. [`crate::labd::mount_report`] reads it as the guest warming up.
pub const CLIENT_NOT_RUNNING: &str =
    "Windows' SMB client is not running yet: the Workstation service has not started";

/// The step every Windows share mount starts with: succeed once the guest's
/// SMB client, the Workstation service (`LanmanWorkstation`), runs.
///
/// Until it runs, `net use` answers system error 67, "The network name
/// cannot be found", which is also what a share name the server does not
/// know answers. On a first boot the service can start minutes after the
/// agent answers. Waiting for the service itself means the retry window of
/// the mapping that follows starts once the client can map at all, and a
/// failure of the mapping is a fault and not the guest starting up (#2300).
/// A disabled service is refused at once, by name.
pub fn windows_smb_client_cmd() -> WindowsMountCmd {
    // `cmd` and `sc` start in well under a second even on a guest that is
    // still busy after its first boot; PowerShell can take many seconds.
    let script = format!(
        "sc query LanmanWorkstation | findstr /c:RUNNING >nul && exit /b 0 \
         & sc qc LanmanWorkstation | findstr /c:DISABLED >nul \
         && (echo Windows' SMB client is disabled: the Workstation service LanmanWorkstation has start type Disabled 1>&2 \
         & exit /b {CLIENT_DISABLED_EXIT}) \
         & echo {CLIENT_NOT_RUNNING} 1>&2 & exit /b 1"
    );
    WindowsMountCmd {
        program: "cmd".to_string(),
        args: vec!["/c".to_string(), script],
        refused_exit: Some(CLIENT_DISABLED_EXIT),
    }
}

/// Build the Windows mount command(s) for a share.
///
/// Each share waits for the Workstation service. The mount plan installs
/// SYSTEM's private credential once after the first wait, before net use.
pub fn windows_mount_cmds(
    gateway: Ipv4Addr,
    share: &str,
    guest_path: &str,
) -> Vec<WindowsMountCmd> {
    let unc = format!("\\\\{gateway}\\{share}");
    let cmd = |program: &str, args: Vec<String>| WindowsMountCmd {
        program: program.to_string(),
        args,
        refused_exit: None,
    };
    if is_drive_letter(guest_path) {
        // Normalise `X:\` to `X:` for net use.
        let letter = &guest_path[..2];
        // A stale remembered mapping on the letter (e.g. from a previous
        // lab run, possibly to another gateway) blocks the fresh `net use` —
        // clear it first. `exit /b 0` because "nothing to delete" exits 2
        // and must not count as a failed mount step.
        let cleanup = cmd(
            "cmd",
            vec![
                "/c".to_string(),
                format!("net use {letter} /delete /y & exit /b 0"),
            ],
        );
        let map = cmd(
            "net",
            vec![
                "use".to_string(),
                letter.to_string(),
                unc,
                "/persistent:yes".to_string(),
            ],
        );
        vec![windows_smb_client_cmd(), cleanup, map]
    } else {
        // Folder-path target: authenticate, then link the folder to the UNC.
        let auth = cmd(
            "net",
            vec!["use".to_string(), unc, "/persistent:yes".to_string()],
        );
        // Encoded, so no layer between here and PowerShell (the agent's
        // command line, `cmd`, PowerShell's own parser) can re-read a
        // backslash or a quote in the path.
        use base64::Engine as _;
        let script = windows_link_script(gateway, share, guest_path);
        let utf16: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let link = WindowsMountCmd {
            program: "powershell".to_string(),
            args: vec![
                "-NoProfile".to_string(),
                "-NonInteractive".to_string(),
                "-EncodedCommand".to_string(),
                base64::engine::general_purpose::STANDARD.encode(utf16),
            ],
            refused_exit: Some(LINK_REFUSED_EXIT),
        };
        vec![windows_smb_client_cmd(), auth, link]
    }
}

/// The PowerShell that makes `guest_path` a directory symbolic link to
/// `\\<gateway>\<share>`, whatever the guest already has there.
///
/// - Nothing there: create the link.
/// - A link to this gateway's share: leave it.
/// - A link to the same share on another gateway (a link vmlab made before
///   the VM's segment moved to another subnet): remove the link, which
///   leaves the share's files alone, and create it again.
/// - Anything else: exit [`LINK_REFUSED_EXIT`] naming the path. A real
///   directory there may hold the user's data, so it is never removed.
///
/// Before succeeding, enumerate through the link to verify SMB access.
///
/// Windows reports a UNC link's target as `UNC\<host>\<share>`; it is
/// compared as `\\<host>\<share>`, case-insensitively. Progress records are
/// silenced because PowerShell writes them to a redirected stderr as CLIXML,
/// which would bury the refusal message in the `share.unmountable` event.
pub fn windows_link_script(gateway: Ipv4Addr, share: &str, guest_path: &str) -> String {
    let quote = |s: &str| format!("'{}'", s.replace('\'', "''"));
    let path = quote(guest_path);
    let target = quote(&format!("\\\\{gateway}\\{share}"));
    let share = quote(share);
    format!(
        r#"$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$path = {path}
$target = {target}
$share = {share}
$current = ''
$item = Get-Item -LiteralPath $path -Force -ErrorAction SilentlyContinue
if ($item) {{
  if ($item.LinkType -eq 'SymbolicLink') {{ $current = [string]@($item.Target)[0] }}
  if ($current -like 'UNC\*') {{ $current = '\' + $current.Substring(3) }}
  if ($current -ne $target) {{
    if ($current -notmatch ('^\\\\[^\\]+\\' + [regex]::Escape($share) + '\\?$')) {{
      [Console]::Error.WriteLine("$path already exists and is not a link vmlab made to share $share, so vmlab will not replace it. Move it aside and run vmlab up again.")
      exit {LINK_REFUSED_EXIT}
    }}
    $item.Delete()
  }}
}}
if ($current -ne $target) {{
  & cmd.exe /c mklink /D $path $target
  if ($LASTEXITCODE -ne 0) {{ exit $LASTEXITCODE }}
}}
try {{
  $entries = [IO.Directory]::EnumerateFileSystemEntries($path).GetEnumerator()
  try {{ [void]$entries.MoveNext() }} finally {{ $entries.Dispose() }}
}} catch {{
  [Console]::Error.WriteLine("Cannot open SMB share $target through ${{path}}: $($_.Exception.Message)")
  exit 1
}}
exit 0
"#
    )
}

/// XP/2003-era drive mapping through the legacy agent (PRD §7.5).
pub(super) fn xp_net_use_cmd(
    gateway: Ipv4Addr,
    share: &str,
    drive_letter: &str,
    user: &str,
    pass: &str,
) -> (String, Vec<String>) {
    let letter = drive_letter.strip_suffix('\\').unwrap_or(drive_letter);
    (
        "net".into(),
        vec![
            "use".into(),
            letter.into(),
            format!(r"\\{gateway}\{share}"),
            pass.into(),
            format!("/user:{user}"),
            "/persistent:yes".into(),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gw() -> Ipv4Addr {
        Ipv4Addr::new(10, 0, 0, 1)
    }

    #[test]
    fn linux_cifs_smb3_with_ro() {
        let (prog, args) = linux_mount_cmd(gw(), "src", "/mnt/src", "u", true, false);
        assert_eq!(prog, "/bin/sh");
        assert!(args[1].contains("PASSWD_FD=3"));
        let joined = args.join(" ");
        assert!(joined.contains("exec mount.cifs"));
        assert!(joined.contains("//10.0.0.1/src"));
        assert!(joined.contains("/mnt/src"));
        assert!(joined.contains("vers=3.0"));
        assert!(joined.contains("username=u,vers="));
        assert!(joined.contains(",ro"));
        assert!(!joined.contains("password"));
    }

    /// The script, run by `/bin/sh` with `path` as PATH and `pw` on stdin.
    fn run_linux_script(path: &std::path::Path, pw: &str) -> std::process::Output {
        use std::io::Write;
        let (prog, args) = linux_mount_cmd(gw(), "src", "/mnt/src", "u", false, false);
        let mut child = std::process::Command::new(prog)
            .args(&args)
            .env("PATH", path)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        // A script that refuses exits without reading the password, possibly
        // before this write.
        if let Err(e) = child.stdin.take().unwrap().write_all(pw.as_bytes()) {
            assert_eq!(e.kind(), std::io::ErrorKind::BrokenPipe, "{e}");
        }
        child.wait_with_output().unwrap()
    }

    /// With cifs-utils, `mount.cifs` gets the mount's arguments and reads
    /// the password on `PASSWD_FD`.
    #[test]
    fn linux_script_hands_mount_cifs_the_password_on_a_descriptor() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let helper = dir.path().join("mount.cifs");
        std::fs::write(
            &helper,
            "#!/bin/sh\nprintf '%s|' \"$PASSWD_FD\" \"$@\"\ncat <&3\n",
        )
        .unwrap();
        std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();
        // `cat` and `printf` from the host, beside the fake helper.
        let path = format!("{}:/usr/bin:/bin", dir.path().display());
        let out = run_linux_script(std::path::Path::new(&path), "secret");
        assert!(out.status.success(), "{out:?}");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "3|//10.0.0.1/src|/mnt/src|-o|username=u,vers=3.0|secret"
        );
    }

    /// Without cifs-utils the agent mounts, from the path the bootstrap
    /// installer gives it; with neither, the step refuses by name.
    #[test]
    fn linux_script_without_any_helper_refuses_naming_cifs_utils() {
        // Where the bootstrap installer puts the Linux agent
        // (`src/template/bootstrap/install.sh`).
        const LINUX_AGENT: &str = "/usr/local/lib/vmlab/vmlab-agent";
        assert!(LINUX_MOUNT_SCRIPT.contains(&format!("agent={LINUX_AGENT}\n")));
        assert!(LINUX_MOUNT_SCRIPT.contains(r#"exec "$agent" --smb-mount "$@""#));
        if std::path::Path::new(LINUX_AGENT).exists() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let out = run_linux_script(dir.path(), "secret");
        assert_eq!(out.status.code(), Some(NO_CIFS_HELPER_EXIT), "{out:?}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("install cifs-utils"));
        // Larger than the pipe's buffer (64 KiB), so the write always ends
        // after the script, which exits without reading it.
        let out = run_linux_script(dir.path(), &"x".repeat(1 << 20));
        assert_eq!(out.status.code(), Some(NO_CIFS_HELPER_EXIT), "{out:?}");
    }

    #[test]
    fn linux_cifs_smb1_no_ro() {
        let (_, args) = linux_mount_cmd(gw(), "old", "/mnt/old", "u", false, true);
        let joined = args.join(" ");
        assert!(joined.contains("vers=1.0"));
        assert!(!joined.contains(",ro"));
    }

    #[test]
    fn drive_letter_detection() {
        assert!(is_drive_letter("X:"));
        assert!(is_drive_letter("d:\\"));
        assert!(!is_drive_letter("C:\\mnt\\data"));
        assert!(!is_drive_letter("/mnt/x"));
        assert!(!is_drive_letter("X"));
    }

    #[test]
    fn windows_drive_letter_net_use() {
        let cmds = windows_mount_cmds(gw(), "data", "X:");
        let [client, cleanup, map] = cmds.as_slice() else {
            panic!("expected the SMB client wait, cleanup and mapping");
        };
        assert_eq!(client, &windows_smb_client_cmd());
        // Cleanup clears any stale remembered mapping and must always
        // exit 0 (the daemon retries failing steps).
        assert_eq!(cleanup.program, "cmd");
        assert!(cleanup.args[1].contains("net use X: /delete /y"));
        assert!(cleanup.args[1].contains("exit /b 0"));
        // Then maps the drive.
        assert_eq!(map.program, "net");
        let joined = map.args.join(" ");
        assert!(joined.starts_with("use X: \\\\10.0.0.1\\data"));
        assert!(!joined.contains("/user:"));
        assert!(joined.contains("/persistent:yes"));
        assert!(cmds[1..].iter().all(|c| c.refused_exit.is_none()));
    }

    /// #2300: every Windows share mount waits for the guest's SMB client
    /// first. Until the Workstation service runs, `net use` answers system
    /// error 67, the same as a share name the server does not know, and on a
    /// first boot that lasted past the mapping's whole retry window.
    #[test]
    fn a_windows_mount_waits_for_the_smb_client_first() {
        for target in ["X:", "C:\\mnt\\data"] {
            let cmds = windows_mount_cmds(gw(), "data", target);
            assert_eq!(cmds[0], windows_smb_client_cmd(), "{target}");
        }
        let client = windows_smb_client_cmd();
        assert_eq!(client.program, "cmd");
        let [c, script] = client.args.as_slice() else {
            panic!("cmd /c and one script: {:?}", client.args);
        };
        assert_eq!(c, "/c");
        // Succeeds only once the service runs.
        assert!(
            script
                .starts_with("sc query LanmanWorkstation | findstr /c:RUNNING >nul && exit /b 0 "),
            "{script}"
        );
        // A disabled service never starts: refused at once, not retried.
        assert_eq!(client.refused_exit, Some(CLIENT_DISABLED_EXIT));
        assert!(
            script.contains("sc qc LanmanWorkstation | findstr /c:DISABLED"),
            "{script}"
        );
        assert!(
            script.contains(&format!("exit /b {CLIENT_DISABLED_EXIT})")),
            "{script}"
        );
        // Anything else is the client still starting: retried, and said so.
        assert!(
            script.ends_with(&format!("echo {CLIENT_NOT_RUNNING} 1>&2 & exit /b 1")),
            "{script}"
        );
        // No credential reaches a step that does not need one.
        assert!(!script.contains("/pass:") && !script.contains("/user:"));
        // A cmd line: nothing in it may close the group it echoes in.
        assert!(!CLIENT_NOT_RUNNING.contains(['(', ')', '&', '|', '<', '>', '^']));
    }

    /// The script a step carries, decoded the way PowerShell decodes
    /// `-EncodedCommand`.
    fn decoded(cmd: &WindowsMountCmd) -> String {
        use base64::Engine as _;
        assert_eq!(
            cmd.args[..3],
            ["-NoProfile", "-NonInteractive", "-EncodedCommand"]
        );
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(&cmd.args[3])
            .unwrap();
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u16::from_le_bytes(*b))
            .collect();
        String::from_utf16(&units).unwrap()
    }

    #[test]
    fn windows_folder_path_links_through_the_encoded_script() {
        let cmds = windows_mount_cmds(gw(), "data", "C:\\mnt\\data");
        let [client, auth, link] = cmds.as_slice() else {
            panic!("expected the SMB client wait, authentication and link check");
        };
        assert_eq!(client, &windows_smb_client_cmd());
        assert_eq!(auth.program, "net");
        assert!(
            auth.args
                .join(" ")
                .starts_with("use \\\\10.0.0.1\\data /persistent:yes")
        );
        assert_eq!(link.program, "powershell");
        assert_eq!(link.refused_exit, Some(LINK_REFUSED_EXIT));
        assert_eq!(
            decoded(link),
            windows_link_script(gw(), "data", "C:\\mnt\\data")
        );
    }

    /// Issue #141: the link step is run on every `up`, so it has to accept a
    /// link already there — and replace one left pointing at the gateway of
    /// a subnet the VM is no longer on.
    #[test]
    fn the_link_script_keeps_or_replaces_a_link_and_never_removes_a_folder() {
        let script = windows_link_script(gw(), "c_repo", "C:\\repo");
        assert!(script.contains("$path = 'C:\\repo'"), "{script}");
        assert!(
            script.contains("$target = '\\\\10.0.0.1\\c_repo'"),
            "{script}"
        );
        // The link itself, never what it points at.
        assert!(
            script.contains("Get-Item -LiteralPath $path -Force"),
            "{script}"
        );
        // Windows reports `UNC\host\share`; compared as `\\host\share`.
        assert!(
            script.contains(
                "if ($current -like 'UNC\\*') { $current = '\\' + $current.Substring(3) }"
            ),
            "{script}"
        );
        assert!(script.contains("if ($current -ne $target) {"), "{script}");
        // Only a link to this share on some gateway is vmlab's to replace;
        // anything else at the path is refused, by name.
        assert!(
            script.contains(r"'^\\\\[^\\]+\\' + [regex]::Escape($share) + '\\?$'"),
            "{script}"
        );
        assert!(
            script.contains(&format!("exit {LINK_REFUSED_EXIT}")),
            "{script}"
        );
        assert!(script.contains("is not a link vmlab made"), "{script}");
        // Removing a directory symbolic link non-recursively removes the
        // link and nothing it points at.
        assert!(script.contains("$item.Delete()"), "{script}");
        assert!(!script.contains("Recurse"), "{script}");
        assert!(script.contains("mklink /D $path $target"), "{script}");
        assert!(script.contains("EnumerateFileSystemEntries($path)"));
        assert!(script.contains("$entries.MoveNext()"));
        assert!(script.contains("Cannot open SMB share"));
        assert_eq!(script.matches("exit 0").count(), 1);
    }

    /// A quote in a path would end PowerShell's string early.
    #[test]
    fn the_link_script_quotes_the_path_for_powershell() {
        let script = windows_link_script(gw(), "data", "C:\\Bob's files");
        assert!(script.contains("$path = 'C:\\Bob''s files'"), "{script}");
    }

    #[test]
    fn macos_mount_uses_a_private_prompt_and_keeps_paths_out_of_scripts() {
        for ro in [false, true] {
            let (cmd, args) = macos_mount_cmd(gw(), "s c", "/Volumes/$x", "a@b", ro);
            assert_eq!(cmd, "/bin/sh");
            assert!(args[1].contains("gets stdin password"));
            assert!(args[1].contains("$env(VMLAB_ACCOUNT) /sbin/mount_smbfs"));
            assert!(args[1].contains("-o rdonly"));
            assert_eq!(args[3], "//a%40b@10.0.0.1/s%20c");
            assert_eq!(args[4], "/Volumes/$x");
            assert_eq!(args[5], if ro { "1" } else { "0" });
        }
    }
}
