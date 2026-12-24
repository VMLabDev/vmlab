#[path = "../../../build/git.rs"]
mod git;
#[path = "../../../build/kvm-tests.rs"]
mod kvm_tests;

fn main() {
    kvm_tests::configure();
    git::watch_head();
    let revision = git::git(&["describe", "--always", "--dirty", "--abbrev=40"])
        .unwrap_or_else(|| "unknown".into());
    println!("cargo:rustc-env=VMLAB_HV_GIT_REV={revision}");
    // Sample --dirty at each rebuild of this script's output. Edits in
    // these source trees refresh it. Other tracked edits alone may not.
    for source in [
        "src",
        "../vmlab-hv/src",
        "../vmlab-hv-proto/src",
        "../vmlab-hv-devices/src",
    ] {
        println!("cargo:rerun-if-changed={source}");
    }
}
