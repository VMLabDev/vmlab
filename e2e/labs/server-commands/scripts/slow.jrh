// The same, but it needs its file only when the client has gone.
use vmlab

fn setup(lab: Lab) -> Result[unit, string] {
    let box = lab.this_vm()?
    box.wait_ready(300)?
    box.exec("/bin/sh", ["-c", "touch /started; sleep 30"])?
    box.copy_to("note.txt", "/note.txt")
}

fn main(lab: Lab) {
    setup(lab).expect("setup failed")
}
