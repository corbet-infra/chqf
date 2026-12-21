//! Event catalogue conformance and byte-equal `cevt` codec compatibility.

use std::collections::{BTreeMap, BTreeSet};

use cdrv::{Event as CdrvEvent, SectorSize, Severity, Subject};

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

    // dataset.converged (Dataset, Info) and dataset.drift (Dataset, Warn)
    let converged = czfs::converge(
        &common::declaration(),
        &zfs,
        &fs,
        "example-host",
        common::at(),
    )
    .expect("fixture convergence succeeds");
    events.extend(converged.plan.events);

    // disk.created (Dataset, Info)
    let created = plan_create_zvol(
        "tank/apps/vmdev/fresh-zvol",
        10_240,
        SectorSize::FOUR_KN,
        &mut log,
        common::at(),
    )
    .expect("4Kn zvol plan succeeds");
    events.extend(created.events);

    // image.cloned and snapshot.created (Dataset, Info)
    let cloned = plan_clone_image(
        "tank/apps/vms/example",
        "tank/apps/vmdev/fresh",
        &zfs,
        &mut log,
        common::at(),
    )
    .expect("clone plan succeeds");
    events.extend(cloned.events);

    // disk.reset (Dataset, Info)
    let reset =
        plan_reset(&disk, CLEAN, &zfs, &fs, &mut log, common::at()).expect("reset plan succeeds");
    events.extend(reset.events);

    // layout.verified with Subject::Host (Info)
    let empty_layout = LayoutDecl {
        tolerance_mib: 1,
        targets: BTreeMap::new(),
    };
    let (host_layout_plan, _) =
        verify(&empty_layout, &FixtureTables::new(), &mut log, common::at())
            .expect("empty layout verifies");
    events.extend(host_layout_plan.events);

    // layout.verified with Subject::Dataset (Info)
    let layout = common::layout();
    let (ok_layout_plan, _) = verify(&layout, &fixture_tables(&layout), &mut log, common::at())
        .expect("matching layout verifies");
    events.extend(ok_layout_plan.events);

    // layout.drift with Subject::Dataset (Error)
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

    // save.removed with Subject::Instance (Info)
    let removed = plan_after_restore(
        RestoreOutcome::Succeeded,
        &disk,
        &fs,
        &mut log,
        common::at(),
    )
    .expect("successful restore plans save removal");
    events.extend(removed.events);

    // save.failed_restore with Subject::Instance (Error)
    let failed = plan_after_restore(RestoreOutcome::Failed, &disk, &fs, &mut log, common::at())
        .expect("failed restore raises event");
    events.extend(failed.events);

    events
}

#[test]
fn all_emitted_kinds_conform_to_builtin_cevt_catalogue() {
    let catalogue = cevt::Catalogue::builtin();
    catalogue
        .validate()
        .expect("builtin cevt catalogue validates");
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
        match &event.subject {
            Subject::Dataset(_) => saw_dataset = true,
            Subject::Instance(_) => saw_instance = true,
            Subject::Host => saw_host = true,
            _ => {}
        }
        match event.severity {
            Severity::Info => saw_info = true,
            Severity::Warn => saw_warn = true,
            Severity::Error => saw_error = true,
        }

        // Exact serialization path used by `czfs/src/main.rs` (`print_plan`).
        let stderr_line = serde_json::to_string(event).expect("czfs serializes event");

        let legacy: cevt::LegacyEvent =
            serde_json::from_str(&stderr_line).expect("cevt::LegacyEvent parses czfs stderr line");
        let legacy_json =
            serde_json::to_string(&legacy).expect("cevt::LegacyEvent serializes back to JSON");
        assert_eq!(
            legacy_json, stderr_line,
            "LegacyEvent JSON must be byte-equal to czfs stderr line for {}",
            event.kind
        );

        let cloud = cevt::Event::from_legacy(legacy.clone());
        let cloud_json =
            serde_json::to_string(&cloud).expect("cevt::Event serializes as CloudEvents 1.0 JSON");
        let cloud_roundtripped: cevt::Event = serde_json::from_str(&cloud_json)
            .expect("CloudEvents 1.0 JSON parses back into cevt::Event");
        assert_eq!(cloud_roundtripped, cloud);

        let legacy_roundtripped = cloud_roundtripped
            .to_legacy()
            .expect("CloudEvents event converts back to cevt::LegacyEvent");
        assert_eq!(legacy_roundtripped, legacy);

        let roundtripped_json = serde_json::to_string(&legacy_roundtripped)
            .expect("round-tripped LegacyEvent serializes");
        assert_eq!(
            roundtripped_json, stderr_line,
            "CloudEvents 1.0 round-trip must preserve exact czfs stderr bytes for {}",
            event.kind
        );
    }

    assert!(saw_dataset, "fixture events must cover Subject::Dataset");
    assert!(saw_instance, "fixture events must cover Subject::Instance");
    assert!(saw_host, "fixture events must cover Subject::Host");
    assert!(saw_info, "fixture events must cover Severity::Info");
    assert!(saw_warn, "fixture events must cover Severity::Warn");
    assert!(saw_error, "fixture events must cover Severity::Error");
}
