//! Parsing the `zfs` JSON documents.

use czfs::zfs::{CommandZfs, Zfs, ZfsJson};

#[test]
fn a_recursive_get_does_not_walk_snapshots() {
    let dir = std::env::temp_dir().join(format!("czfs-get-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("stub dir");
    let stub = dir.join("zfs");
    let log = dir.join("calls.log");
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nprintf '{{\"datasets\":{{}}}}'\n",
        log.display()
    );
    crate::common::write_and_run(&stub, &script, || {
        let zfs = CommandZfs::with_program(stub.display().to_string());
        zfs.get("tank", &["compression", "atime"], true)
            .expect("recursive");
        zfs.get("tank", &["compression"], false).expect("one");
    });
    let calls = std::fs::read_to_string(&log).expect("calls");
    std::fs::remove_dir_all(&dir).expect("cleanup");
    assert_eq!(
        calls,
        "get -j -p -r -t filesystem,volume compression,atime tank\nget -j -p compression tank\n"
    );
}

#[test]
fn a_recorded_zfs_get_document_parses() {
    let document = ZfsJson::parse(include_str!("../../fixtures/zfs-get.json"), "zfs get -j")
        .expect("the recorded document parses");

    let data = document
        .datasets
        .get("tank/apps/data")
        .expect("recorded dataset");
    assert_eq!(data.properties["recordsize"].value, "32768");
    assert!(data.properties["recordsize"].is_local());
    assert_eq!(
        data.properties["compression"].source.as_deref(),
        Some("local")
    );
    assert!(
        !document.datasets["tank/media"].properties["compression"].is_local(),
        "a default is not local"
    );
}

#[test]
fn a_recorded_zfs_list_document_parses() {
    let document = ZfsJson::parse(include_str!("../../fixtures/zfs-list.json"), "zfs list -j")
        .expect("the recorded document parses");
    assert_eq!(
        document.names(),
        vec![
            "tank",
            "tank/apps",
            "tank/apps/data",
            "tank/media",
            "tank/media/archive",
        ]
    );
}
