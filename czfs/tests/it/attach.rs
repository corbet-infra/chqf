use std::path::PathBuf;
use std::process::Command;

/// The example `attach_any`, which `cargo test` builds beside the tests.
fn attach_any() -> PathBuf {
    let test = std::env::current_exe().expect("this test");
    // Cargo's layouts differ in how deep a test lies below the profile's directory.
    test.ancestors()
        .map(|dir| dir.join("examples/attach_any"))
        .find(|example| example.is_file())
        .expect("the example attach_any beside the tests")
}

#[test]
fn a_restarted_volume_is_attached_to_a_running_container() {
    let namespaces = Command::new("unshare")
        .args(["-rm", "true"])
        .status()
        .is_ok_and(|status| status.success());
    if !namespaces {
        eprintln!("attach: SKIPPED, no unprivileged user namespaces here");
        return;
    }
    let dir = std::env::temp_dir().join(format!("czfs-attach-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch directory");
    let output = Command::new("unshare")
        .args(["-rm", "--propagation", "unchanged", "bash"])
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/it/attach.sh"))
        .arg(attach_any())
        .arg(&dir)
        .output()
        .expect("unshare");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
