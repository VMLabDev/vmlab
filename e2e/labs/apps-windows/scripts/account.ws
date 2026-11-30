// Creates the default login's account as SYSTEM, before `up` applies
// autologon to it, and makes it an administrator so that RDP takes it.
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
    Ok(())
}

fn main(lab: Lab) {
    create(lab).expect("account provision failed")
}
