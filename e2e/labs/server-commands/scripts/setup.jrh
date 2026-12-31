// Provision: puts a file from beside this script into the guest. Both are on the
// machine of the client.
use vmlab

fn setup(lab: Lab) -> Result[unit, string] {
    let box = lab.this_vm()?
    box.wait_ready(300)?
    box.copy_to("note.txt", "/note.txt")
}

fn main(lab: Lab) {
    setup(lab).expect("setup failed")
}
