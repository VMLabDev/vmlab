use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn run(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_vmlab"))
        .args(args)
        .current_dir(root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("XDG_RUNTIME_DIR", root.join("runtime"))
        .env_remove("VMLAB_INSTANCE")
        .output()
        .unwrap()
}

#[test]
fn interface_names_and_explicit_paths() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let help = run(root, &["--help"]);
    let help = String::from_utf8_lossy(&help.stdout);
    assert!(
        help.contains("jrhi") && !help.contains("wscripti"),
        "{help}"
    );
    for verb in ["jrhi", "wscripti"] {
        let result = run(root, &[verb]);
        assert!(result.status.success(), "{result:?}");
        let default = fs::read_to_string(root.join(format!("vmlab.{verb}"))).unwrap();
        assert!(default.contains("type Vm = Machine"));
        let path = format!("explicit.{verb}");
        assert!(run(root, &[verb, &path]).status.success());
        assert_eq!(fs::read_to_string(root.join(path)).unwrap(), default);
    }
}

#[test]
fn validation_warns_once_per_local_file_and_keeps_stdout() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let config = root.join("vmlab.wcl");
    let lab = r#"import <vmlab.wcl>
lab "scripts" {
  vm "v" { template = "scratch" arch = "x86_64" profile = "linux-generic" disk = 1GiB
    provision "setup.ws" { }
  }
  container "c" { image = "nginx" profile = "container" provision "setup.ws" { } }
  on "lab.up" { run = "event.wscript" }
}
template "t" {
  arch = "x86_64" version = "1" profile = "linux-generic" disk = 1GiB
  source "scratch" { }
  provision "setup.ws" { }
  first_boot = "setup.ws"
  variant "one" { default = true first_boot = "setup.ws" provision "setup.ws" { } }
}
"#;
    fs::write(&config, lab).unwrap();
    let handler = "fn handle(event: Event, lab: Lab) {}";
    fs::write(root.join("event.wscript"), handler).unwrap();
    let setup = "fn main(lab: Lab) {}";
    fs::write(root.join("setup.ws"), setup).unwrap();
    fs::write(root.join("setup.jrh"), "invalid script").unwrap();
    let old = run(root, &["validate"]);
    let warnings = String::from_utf8_lossy(&old.stderr);
    assert!(old.status.success(), "{warnings}");
    for file in ["setup.ws", "event.wscript"] {
        assert_eq!(warnings.matches(file).count(), 1, "{warnings}");
    }
    assert!(warnings.contains(".jrh") && !warnings.contains("W0003"));
    fs::remove_file(root.join("setup.ws")).unwrap();
    let missing = run(root, &["validate"]);
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("setup.jrh"));
    let missing = run(root, &["script", "setup.ws"]);
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("setup.jrh"));
    fs::write(
        &config,
        lab.replace(".wscript", ".jrh").replace(".ws", ".jrh"),
    )
    .unwrap();
    fs::write(root.join("setup.jrh"), setup).unwrap();
    fs::write(root.join("event.jrh"), handler).unwrap();
    let new = run(root, &["validate"]);
    assert!(new.status.success(), "{new:?}");
    assert_eq!(old.stdout, new.stdout);
    assert!(!String::from_utf8_lossy(&new.stderr).contains("legacy Jarrah"));
}
