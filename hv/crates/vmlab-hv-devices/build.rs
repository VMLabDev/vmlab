use std::path::Path;
use std::process::Command;

/// What the modules of the general shader of the Apple M1's GPU declare.
#[path = "../vmlab-hv-agx/src/translate/general/forms.rs"]
#[allow(dead_code, reason = "the translator takes the rest")]
mod forms;

fn main() {
    pkg_config::Config::new()
        .atleast_version("1.3.0")
        .probe("virglrenderer")
        .expect("virtio-gpu requires virglrenderer >= 1.3.0");
    pkg_config::probe_library("egl").expect("GPU scanout requires EGL");
    pkg_config::probe_library("gbm").expect("GPU scanout requires GBM");
    general_shader();
}

/// The modules of the general shader (card #3736): `general-<form>-draw.spv` and
/// `general-<form>-probe.spv` for each form, by `glslangValidator`, which the
/// build of virglrenderer needs too. `GLSLANG` names another one.
fn general_shader() {
    let dir = "../vmlab-hv-agx/src/translate/general";
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed={dir}/forms.rs");
    println!("cargo::rerun-if-changed={dir}/general.frag");
    println!("cargo::rerun-if-env-changed=GLSLANG");
    let glslang = std::env::var("GLSLANG").unwrap_or_else(|_| "glslangValidator".into());
    let source = std::fs::read_to_string(format!("{dir}/general.frag")).expect("general.frag");
    let out = std::env::var("OUT_DIR").expect("OUT_DIR");
    let out = Path::new(&out);
    for (n, form) in forms::FORMS.iter().enumerate() {
        for (probe, name) in [(false, "draw"), (true, "probe")] {
            let text = source.replacen("INTERFACE\n", &forms::interface(form, probe), 1);
            let from = out.join(format!("general-{n}-{name}.frag"));
            std::fs::write(&from, text).expect("the source of a general shader");
            let made = Command::new(&glslang)
                .args(["-V", "--target-env", "vulkan1.3", "-S", "frag", "-o"])
                .args([&out.join(format!("general-{n}-{name}.spv")), &from])
                .output()
                .unwrap_or_else(|e| {
                    panic!("{glslang} (glslang-tools) makes the general shader: {e}")
                });
            assert!(
                made.status.success(),
                "{glslang} refuses general-{n}-{name}.frag:\n{}{}",
                String::from_utf8_lossy(&made.stdout),
                String::from_utf8_lossy(&made.stderr)
            );
        }
    }
}
