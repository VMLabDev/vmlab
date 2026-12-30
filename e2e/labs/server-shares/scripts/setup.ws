// Provision: puts a file of the client into the guest.
use vmlab

fn setup(lab: Lab) -> Result[unit, string] {
    let reader = lab.this_vm()?
    reader.wait_ready(300)?
    reader.copy_to("../files/free/note.txt", "/note.txt")
}

fn main(lab: Lab) {
    setup(lab).expect("setup failed")
}
