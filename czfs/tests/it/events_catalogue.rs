//! Event catalogue conformance and byte-equal `cevt` codec compatibility.

use std::collections::{BTreeMap, BTreeSet};

use cdrv::{Event as CdrvEvent, SectorSize, Severity};

use czfs::disks::{CLEAN, InstanceDisk, plan_clone_image, plan_create_zvol, plan_reset};
use czfs::fixture::{FixtureFs, FixtureTables, FixtureZfs};
use czfs::layout::{LayoutDecl, verify};
use czfs::save::{RestoreOutcome, plan_after_restore};

use crate::common;

const EMITTED_KINDS: [&str; 10] = [
    "dataset.converged",
    "dataset.drift",
    "disk.created",
    "disk.reset",
    "image.cloned",
    "snapshot.created",
    "layout.verified",
    "layout.drift",
    "save.removed",
    "save.failed_restore",
];

fn example_disk() -> InstanceDisk {
    common::state()
        .instances
        .get("example-vm")
        .cloned()
        .expect("fixture instance")
}

fn fixture_tables(decl: &LayoutDecl) -> FixtureTables {
    let mut tables = FixtureTables::new();
    for target in decl.targets.values() {
        tables.insert(target.device.clone(), common::sfdisk());
    }
    tables
}

fn collect_fixture_events() -> Vec<CdrvEvent> {
    let state = common::state();
    let zfs = FixtureZfs::new(&state);
    let fs = FixtureFs::new(&state);
    let disk = example_disk();
    let mut log = common::log();
    let mut events = Vec::new();

    // dataset.converged (dataset, Info) and dataset.drift (dataset, Warn)
    let converged = czfs::converge(
        &common::declaration(),
        &zfs,
        &fs,
        "example-host",
        common::at(),
    )
    .expect("fixture convergence succeeds");
    events.extend(converged.plan.events);

    // disk.created (dataset, Info)
    let created = plan_create_zvol(
        "tank/apps/vmdev/fresh-zvol",
        10_240,
        SectorSize::FOUR_KN,
        &mut log,
        common::at(),
    )
    .expect("4Kn zvol plan succeeds");
    events.extend(created.events);

    // image.cloned and snapshot.created (dataset, Info)
    let cloned = plan_clone_image(
        "tank/apps/vms/example",
        "tank/apps/vmdev/fresh",
        &zfs,
        &mut log,
        common::at(),
    )
    .expect("clone plan succeeds");
    events.extend(cloned.events);

    // disk.reset (dataset, Info)
    let reset =
        plan_reset(&disk, CLEAN, &zfs, &fs, &mut log, common::at()).expect("reset plan succeeds");
    events.extend(reset.events);

    // layout.verified with a host subject (Info)
    let empty_layout = LayoutDecl {
        tolerance_mib: 1,
        targets: BTreeMap::new(),
    };
    let (host_layout_plan, _) =
        verify(&empty_layout, &FixtureTables::new(), &mut log, common::at())
            .expect("empty layout verifies");
    events.extend(host_layout_plan.events);

    // layout.verified with a dataset subject (Info)
    let layout = common::layout();
    let (ok_layout_plan, _) = verify(&layout, &fixture_tables(&layout), &mut log, common::at())
        .expect("matching layout verifies");
    events.extend(ok_layout_plan.events);

    // layout.drift with a dataset subject (Error)
    let mut drifted_layout = common::layout();
    drifted_layout
        .targets
        .get_mut("example-disk")
        .expect("fixture target")
        .partitions[0]
        .name = "NOT-ESP".to_owned();
    let (drift_layout_plan, _) = verify(
        &drifted_layout,
        &fixture_tables(&drifted_layout),
        &mut log,
        common::at(),
    )
    .expect("drifted layout verifies");
    events.extend(drift_layout_plan.events);

    // save.removed with an instance subject (Info)
    let removed = plan_after_restore(
        RestoreOutcome::Succeeded,
        &disk,
        &fs,
        &mut log,
        common::at(),
    )
    .expect("successful restore plans save removal");
    events.extend(removed.events);

    // save.failed_restore with an instance subject (Error)
    let failed = plan_after_restore(RestoreOutcome::Failed, &disk, &fs, &mut log, common::at())
        .expect("failed restore raises event");
    events.extend(failed.events);

    events
}

#[test]
fn all_emitted_kinds_conform_to_builtin_cevt_catalogue() {
    let catalogue = cevt::Catalogue::machines().expect("machines catalogue parses");
    catalogue
        .validate()
        .expect("machines cevt catalogue validates");
    catalogue
        .check_emitted(EMITTED_KINDS)
        .expect("every czfs event kind is catalogued");

    let czfs_entries = catalogue.by_emitter("czfs");
    assert_eq!(czfs_entries.len(), 10);

    let catalogued_kinds: BTreeSet<&str> = czfs_entries
        .iter()
        .map(|entry| entry.kind.as_str())
        .collect();
    let expected_kinds: BTreeSet<&str> = EMITTED_KINDS.into_iter().collect();
    assert_eq!(catalogued_kinds, expected_kinds);

    let emitted = collect_fixture_events();
    let emitted_kinds: BTreeSet<&str> = emitted.iter().map(|event| event.kind.as_str()).collect();
    catalogue
        .check_emitted(emitted_kinds.iter().copied())
        .expect("every fixture-emitted event kind is catalogued");
    assert_eq!(emitted_kinds, expected_kinds);
}

#[test]
fn fixture_events_are_byte_equal_through_legacy_and_cloudevents_codec() {
    let events = collect_fixture_events();
    assert!(!events.is_empty());

    let mut saw_dataset = false;
    let mut saw_instance = false;
    let mut saw_host = false;
    let mut saw_info = false;
    let mut saw_warn = false;
    let mut saw_error = false;

    for event in &events {
        match (event.subject.kind.as_str(), event.subject.id.as_deref()) {
            ("dataset", Some(_)) => saw_dataset = true,
            ("instance", Some(_)) => saw_instance = true,
            ("host", None) => saw_host = true,
            other => panic!("unexpected subject {other:?} for {}", event.kind),
        }
        match event.severity {
            Severity::Info => saw_info = true,
            Severity::Warn => saw_warn = true,
            Severity::Error => saw_error = true,
        }

        // Exact serialization path used by `czfs/src/main.rs` (`print_plan`).
        let legacy = event.to_legacy().expect("event converts to legacy shape");
        let stderr_line = serde_json::to_string(&legacy).expect("czfs serializes legacy event");

        let cloud_json =
            serde_json::to_string(event).expect("cevt::Event serializes as CloudEvents 1.0 JSON");
        assert!(
            cloud_json.contains("\"specversion\":\"1.0\""),
            "CloudEvents JSON must carry specversion 1.0 for {}: {cloud_json}",
            event.kind
        );
        let cloud_roundtripped: CdrvEvent = serde_json::from_str(&cloud_json)
            .expect("CloudEvents 1.0 JSON parses back into cdrv::Event");
        assert_eq!(&cloud_roundtripped, event);

        let back_from_stderr: CdrvEvent = CdrvEvent::from_json_dual(&stderr_line)
            .expect("legacy stderr line parses through from_json_dual");
        assert_eq!(&back_from_stderr, event);
        let back_stderr_legacy = back_from_stderr
            .to_legacy()
            .expect("dual-decoded event converts back to legacy");
        assert_eq!(
            serde_json::to_string(&back_stderr_legacy).expect("legacy serializes"),
            stderr_line,
            "legacy round-trip must preserve exact czfs stderr bytes for {}",
            event.kind
        );

        let back_from_cloud: CdrvEvent = CdrvEvent::from_json_dual(&cloud_json)
            .expect("CloudEvents JSON parses through from_json_dual");
        assert_eq!(&back_from_cloud, event);
        let back_cloud_legacy = back_from_cloud
            .to_legacy()
            .expect("cloud-decoded event converts back to legacy");
        assert_eq!(
            serde_json::to_string(&back_cloud_legacy).expect("legacy serializes"),
            stderr_line,
            "CloudEvents round-trip must preserve exact czfs stderr bytes for {}",
            event.kind
        );
    }

    assert!(saw_dataset, "fixture events must cover a dataset subject");
    assert!(
        saw_instance,
        "fixture events must cover an instance subject"
    );
    assert!(saw_host, "fixture events must cover a host subject");
    assert!(saw_info, "fixture events must cover Severity::Info");
    assert!(saw_warn, "fixture events must cover Severity::Warn");
    assert!(saw_error, "fixture events must cover Severity::Error");
}
