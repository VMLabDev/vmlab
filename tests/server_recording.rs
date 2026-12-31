//! The delivery helper reports only labs with a pending file.

use std::fs;
use std::process::Command;

#[test]
fn a_pending_recording_keeps_only_its_own_lab_served() {
    let state = tempfile::tempdir().unwrap();
    let client = state.path().join("clients").join("a".repeat(32));
    let dir = client.join("recordings/capture");
    let video = dir.join("video.mp4");
    let target = client.join("root/lab/out.mp4");
    fs::create_dir_all(&dir).unwrap();
    fs::write(&video, b"complete").unwrap();
    let ready = serde_json::json!({
        "root": "/lab", "video": video, "target": target, "timeline": false
    });
    fs::write(dir.join("ready.json"), ready.to_string()).unwrap();
    let broken = client.join("recordings/broken");
    fs::create_dir(&broken).unwrap();
    fs::write(broken.join("ready.json"), b"invalid").unwrap();
    let retry = || {
        let reply = Command::new(env!("CARGO_BIN_EXE_vmlab"))
            .arg("__deliver")
            .arg(&client)
            .output()
            .unwrap();
        assert!(reply.status.success(), "{reply:?}");
        serde_json::from_slice::<Vec<String>>(&reply.stdout).unwrap()
    };
    assert_eq!(retry(), ["/lab"]);
    assert!(video.exists());
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    assert!(retry().is_empty());
    assert_eq!(fs::read(&target).unwrap(), b"complete");
    assert!(!dir.exists());
    fs::write(&target, b"new").unwrap();
    assert!(retry().is_empty());
    assert_eq!(fs::read(&target).unwrap(), b"new");
}
