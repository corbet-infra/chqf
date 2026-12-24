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

/// The shape OpenZFS 2.3 writes (`zfs_main.c` and `zprop_nvlist_one_property`): every entry with name, type, pool and createtxg, every
/// property with its value and a source OBJECT. Two properties per dataset, asked in one call.
const OPENZFS_GET: &str = r#"{"output_version":{"command":"zfs get","vers_major":0,"vers_minor":1},"datasets":{
"tank/apps":{"name":"tank/apps","type":"FILESYSTEM","pool":"tank","createtxg":"10","properties":{
"compression":{"value":"zstd","source":{"type":"LOCAL","data":"-"}},
"atime":{"value":"off","source":{"type":"DEFAULT","data":"-"}}}},
"tank/apps/data":{"name":"tank/apps/data","type":"FILESYSTEM","pool":"tank","createtxg":"1176","properties":{
"compression":{"value":"zstd","source":{"type":"INHERITED","data":"tank/apps"}},
"atime":{"value":"off","source":{"type":"NONE","data":"-"}}}}}}"#;

#[test]
fn two_properties_in_openzfs_output_are_read() {
    let parsed = ZfsJson::parse(OPENZFS_GET, "zfs get -j").expect("OpenZFS output parses");
    let sets = parsed.properties();
    let source = |dataset: &str, property: &str| sets[dataset][property].source.clone();

    assert_eq!(sets["tank/apps"].len(), 2);
    assert_eq!(sets["tank/apps"]["compression"].value, "zstd");
    assert!(sets["tank/apps"]["compression"].is_local());
    assert_eq!(source("tank/apps", "atime").as_deref(), Some("default"));
    assert_eq!(sets["tank/apps/data"]["atime"].value, "off");
    assert_eq!(
        source("tank/apps/data", "compression").as_deref(),
        Some("inherited from tank/apps")
    );
    assert_eq!(source("tank/apps/data", "atime").as_deref(), Some("-"));
}

/// `zfs list -j` carries properties too, each with a source object: the names must still be read.
#[test]
fn a_list_document_from_openzfs_parses() {
    let text = r#"{"output_version":{"command":"zfs list","vers_major":0,"vers_minor":1},"datasets":{
"tank":{"name":"tank","type":"FILESYSTEM","pool":"tank","createtxg":"1","properties":{
"used":{"value":"290K","source":{"type":"NONE","data":"-"}},
"available":{"value":"30.5G","source":{"type":"NONE","data":"-"}}}}}}"#;
    let parsed = ZfsJson::parse(text, "zfs list -j").expect("OpenZFS output parses");
    assert_eq!(parsed.names(), vec!["tank"]);
}

/// Three answers as a real system gave them (OpenZFS 2.4.5); the pool name is an example and the size made up.
const REAL_GET_PARSABLE: &str = r#"{"output_version":{"command":"zfs get","vers_major":0,"vers_minor":1},"datasets":{"tank":{"name":"tank","type":"FILESYSTEM","pool":"tank","createtxg":"1","properties":{"compression":{"value":"zstd","source":{"type":"LOCAL","data":"-"}},"atime":{"value":"off","source":{"type":"LOCAL","data":"-"}},"quota":{"value":"0","source":{"type":"DEFAULT","data":"-"}},"mountpoint":{"value":"/tank","source":{"type":"LOCAL","data":"-"}}}}}}"#;
const REAL_GET: &str = r#"{"output_version":{"command":"zfs get","vers_major":0,"vers_minor":1},"datasets":{"tank":{"name":"tank","type":"FILESYSTEM","pool":"tank","createtxg":"1","properties":{"compression":{"value":"zstd","source":{"type":"LOCAL","data":"-"}},"quota":{"value":"none","source":{"type":"DEFAULT","data":"-"}}}}}}"#;
const REAL_LIST: &str = r#"{"output_version":{"command":"zfs list","vers_major":0,"vers_minor":1},"datasets":{"tank":{"name":"tank","type":"FILESYSTEM","pool":"tank","createtxg":"1","properties":{"used":{"value":"1073741824","source":{"type":"NONE","data":"-"}},"quota":{"value":"0","source":{"type":"DEFAULT","data":"-"}},"compression":{"value":"zstd","source":{"type":"LOCAL","data":"-"}}}}}}"#;

#[test]
fn real_zfs_answers_are_read() {
    let get = ZfsJson::parse(REAL_GET_PARSABLE, "zfs get -j")
        .expect("get -j -p")
        .properties();
    assert_eq!(get["tank"].len(), 4);
    assert!(get["tank"]["compression"].is_local());
    assert_eq!(get["tank"]["quota"].value, "0");
    assert_eq!(get["tank"]["quota"].source.as_deref(), Some("default"));

    let plain = ZfsJson::parse(REAL_GET, "zfs get -j")
        .expect("get -j")
        .properties();
    assert_eq!(plain["tank"]["quota"].value, "none");

    let list = ZfsJson::parse(REAL_LIST, "zfs list -j").expect("list -j -p");
    assert_eq!(list.names(), vec!["tank"]);
    let used = &list.datasets["tank"].properties["used"];
    assert_eq!(
        used.source.as_deref(),
        Some("-"),
        "NONE reads as the column does"
    );
}
