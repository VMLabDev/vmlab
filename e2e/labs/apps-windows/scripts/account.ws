// Creates the default login's account as SYSTEM, before `up` applies
// autologon to it, and makes it an administrator so that RDP takes it. It
// also turns off the first sign-in animation: until that animation ends it
// covers the new account's desktop, and the program's window under it gets
// no keys.
use vmlab

fn create(lab: Lab) -> Result[unit, string] {
    let me = lab.this_vm()?
    let system = me.as_login("SYSTEM")?
    for login in me.logins() {
        let Some(password) = login.password else { continue }
        let made = system.exec("net", ["user", login.user, password, "/add"])?
        lab.log(fmt("e2e-account {} add: exit {}", login.user, made.exit_code))
        let admin = system.exec("net", ["localgroup", "Administrators", login.user, "/add"])?
        lab.log(fmt("e2e-account {} admin: exit {}", login.user, admin.exit_code))
    }
    let policy = "HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Policies\\System"
    let anim = system.exec("reg", ["add", policy, "/v", "EnableFirstLogonAnimation", "/t", "REG_DWORD", "/d", "0", "/f"])?
    lab.log(fmt("e2e-account first sign-in animation off: exit {}", anim.exit_code))
    Ok(())
}

fn main(lab: Lab) {
    create(lab).expect("account provision failed")
}
