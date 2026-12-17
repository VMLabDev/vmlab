//! `vmlab-agent --smb-mount`: mount a lab SMB share where the guest has no
//! `mount.cifs` (PRD §7.5).
//!
//! The mount plan's Linux step runs `mount.cifs` with the password on a file
//! descriptor when cifs-utils is installed. Busybox `mount` and util-linux
//! `mount` without the helper take the password only in `-o`, which puts it
//! on an argv every account can read. So without the helper the step runs
//! this: the password comes on stdin, and the agent hands the kernel the
//! mount data itself with mount(2). No argv, file or environment holds it.
//!
//! Called as `--smb-mount //<host>/<share> <target> -o <options>`, the
//! arguments of `mount.cifs`. The exit codes are `mount.cifs`'s: 1 for a
//! wrong call and 32 for a failed mount.

use std::ffi::CString;
use std::io::Read;
use std::net::IpAddr;

/// What one call mounts: the mount(2) flags and the cifs data string.
#[derive(Debug, PartialEq, Eq)]
pub struct Mount {
    pub source: String,
    pub target: String,
    pub readonly: bool,
    pub data: String,
}

/// `args` (after `--smb-mount`) and `password` as the mount to make.
///
/// The data names `unc=` and, for an address literal, `ip=`, as busybox
/// `mount` added them: an older kernel finds the server by these alone. A
/// comma in the password is doubled, the kernel's escape for it.
pub fn plan(args: &[String], password: &str) -> Result<Mount, String> {
    let [source, target, flag, options] = args else {
        return Err("usage: --smb-mount //<host>/<share> <target> -o <options>".into());
    };
    if flag != "-o" {
        return Err(format!("expected -o, got {flag:?}"));
    }
    let unc = source
        .strip_prefix("//")
        .filter(|rest| {
            rest.split_once('/')
                .is_some_and(|(h, s)| !h.is_empty() && !s.is_empty())
        })
        .ok_or_else(|| format!("{source:?} is not //<host>/<share>"))?;
    let host = unc.split('/').next().unwrap_or_default();
    let mut readonly = false;
    let mut data: Vec<String> = Vec::new();
    for option in options.split(',').filter(|o| !o.is_empty()) {
        let key = option.split('=').next().unwrap_or_default();
        match key {
            "ro" => readonly = true,
            "rw" => readonly = false,
            // The password only ever comes on stdin.
            "password" | "pass" | "password2" | "credentials" | "cred" => {
                return Err(format!("option {key:?} is not taken on the command line"));
            }
            _ => data.push(option.to_string()),
        }
    }
    data.push(format!("unc=\\\\{}", unc.replace('/', "\\")));
    if !data
        .iter()
        .any(|o| o.starts_with("ip=") || o.starts_with("addr="))
        && host.parse::<IpAddr>().is_ok()
    {
        data.push(format!("ip={host}"));
    }
    data.push(format!("password={}", password.replace(',', ",,")));
    Ok(Mount {
        source: source.clone(),
        target: target.clone(),
        readonly,
        data: data.join(","),
    })
}

/// The password on stdin, without one trailing line end.
fn read_password() -> std::io::Result<String> {
    let mut bytes = Vec::new();
    std::io::stdin().read_to_end(&mut bytes)?;
    while matches!(bytes.last(), Some(b'\n' | b'\r')) {
        bytes.pop();
    }
    String::from_utf8(bytes)
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "not UTF-8"))
}

/// Overwrite `s` before it is freed.
fn wipe(s: String) {
    let mut bytes = s.into_bytes();
    for b in bytes.iter_mut() {
        // SAFETY: a valid, exclusive pointer into `bytes`.
        unsafe { std::ptr::write_volatile(b, 0) };
    }
}

pub fn main(args: &[String]) -> ! {
    let password = match read_password() {
        Ok(p) if !p.is_empty() => p,
        Ok(_) => fail(1, "no password on stdin"),
        Err(e) => fail(1, &format!("reading the password from stdin: {e}")),
    };
    let mount = plan(args, &password);
    wipe(password);
    let mount = match mount {
        Ok(m) => m,
        Err(e) => fail(1, &e),
    };
    let (Ok(source), Ok(target), Ok(data)) = (
        CString::new(mount.source.as_str()),
        CString::new(mount.target.as_str()),
        CString::new(mount.data),
    ) else {
        fail(1, "an argument holds a NUL byte");
    };
    let flags = if mount.readonly { libc::MS_RDONLY } else { 0 };
    // SAFETY: every pointer is a NUL-terminated string that outlives the call.
    let rc = unsafe {
        libc::mount(
            source.as_ptr(),
            target.as_ptr(),
            c"cifs".as_ptr(),
            flags,
            data.as_ptr().cast(),
        )
    };
    let error = std::io::Error::last_os_error();
    wipe(data.into_string().unwrap_or_default());
    if rc != 0 {
        fail(
            32,
            &format!("mounting {} on {}: {error}", mount.source, mount.target),
        );
    }
    std::process::exit(0);
}

fn fail(code: i32, message: &str) -> ! {
    eprintln!("vmlab-agent --smb-mount: {message}");
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(opts: &str) -> Vec<String> {
        ["//10.0.0.1/src", "/mnt/src", "-o", opts]
            .map(String::from)
            .to_vec()
    }

    #[test]
    fn data_carries_the_share_the_address_and_the_password() {
        let m = plan(&args("username=u,vers=3.0,ro"), "pw").unwrap();
        assert!(m.readonly);
        assert_eq!(m.source, "//10.0.0.1/src");
        assert_eq!(m.target, "/mnt/src");
        assert_eq!(
            m.data,
            r"username=u,vers=3.0,unc=\\10.0.0.1\src,ip=10.0.0.1,password=pw"
        );
    }

    #[test]
    fn a_comma_in_the_password_is_escaped() {
        let m = plan(&args("username=u,vers=1.0"), "a,b").unwrap();
        assert!(!m.readonly);
        assert!(m.data.ends_with("password=a,,b"), "{}", m.data);
    }

    #[test]
    fn a_host_name_gets_no_ip_option() {
        let a = ["//server/src", "/m", "-o", "username=u"].map(String::from);
        let m = plan(&a, "p").unwrap();
        assert!(!m.data.contains("ip="), "{}", m.data);
    }

    #[test]
    fn a_password_on_the_command_line_is_refused() {
        assert!(plan(&args("username=u,password=x"), "p").is_err());
        assert!(plan(&args("credentials=/f"), "p").is_err());
    }

    #[test]
    fn a_malformed_call_is_refused() {
        assert!(plan(&args("x")[..3], "p").is_err());
        let a = ["10.0.0.1/src", "/m", "-o", "username=u"].map(String::from);
        assert!(plan(&a, "p").is_err());
        let a = ["//10.0.0.1/src", "/m", "-x", "username=u"].map(String::from);
        assert!(plan(&a, "p").is_err());
    }
}
