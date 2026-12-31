use vmlab

fn setup(lab: Lab) -> Result[unit, string] {
    let box = lab.this_vm()?
    box.wait_ready(300)?
    box.copy_to("serve.py", "/serve.py")
    box.exec("sh", ["-c", "setsid nohup python3 /serve.py >/dev/null 2>&1 </dev/null &"])?
    Ok(())
}

fn main(lab: Lab) {
    setup(lab).expect("setup failed")
}
