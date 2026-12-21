//! Event catalogue conformance and byte-equal `cevt` codec compatibility.

use std::collections::{BTreeMap, BTreeSet};
use std::process::Output;
use std::sync::atomic::{AtomicUsize, Ordering};

use cdrv::{Event as CdrvEvent, SectorSize, Severity};

use czfs::disks::{CLEAN, InstanceDisk, plan_clone_image, plan_create_zvol, plan_reset};
use czfs::fixture::{FixtureFs, FixtureTables, FixtureZfs};
use czfs::layout::{LayoutDecl, verify};
use czfs::save::{RestoreOutcome, plan_after_restore};

use crate::{cli, common};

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
fn all_emitted_kinds_conform_to_machines_cevt_catalogue() {
    let machines = cevt::Catalogue::machines().expect("machines catalogue parses");
    machines
        .validate()
        .expect("machines cevt catalogue validates");
    machines
        .check_emitted(EMITTED_KINDS)
        .expect("every czfs event kind is in the machines catalogue");

    let czfs_entries = machines.by_emitter("czfs");
    assert_eq!(czfs_entries.len(), 10);

    let catalogued_kinds: BTreeSet<&str> = czfs_entries
        .iter()
        .map(|entry| entry.kind.as_str())
        .collect();
    let expected_kinds: BTreeSet<&str> = EMITTED_KINDS.into_iter().collect();
    assert_eq!(catalogued_kinds, expected_kinds);

    let emitted = collect_fixture_events();
    let emitted_kinds: BTreeSet<&str> = emitted.iter().map(|event| event.kind.as_str()).collect();
    machines
        .check_emitted(emitted_kinds.iter().copied())
        .expect("every fixture-emitted event kind is in the machines catalogue");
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

        // The legacy wire shape selectable with `--events-wire legacy` is
        // the `to_legacy()` conversion exercised below.

        let cloud_json =
            serde_json::to_string(event).expect("cevt::Event serializes as CloudEvents 1.0 JSON");
        assert!(
            serde_json::from_str::<serde_json::Value>(&cloud_json)
                .expect("CloudEvents JSON parses as a value")["specversion"]
                == "1.0",
            "CloudEvents JSON must carry specversion 1.0 for {}: {cloud_json}",
            event.kind
        );
        let cloud_roundtripped: cevt::Event = serde_json::from_str(&cloud_json)
            .expect("CloudEvents 1.0 JSON parses back into cevt::Event");
        assert_eq!(cloud_roundtripped, *event);
        assert_eq!(
            serde_json::to_string(&cloud_roundtripped)
                .expect("cevt::Event serializes as CloudEvents 1.0 JSON"),
            cloud_json,
            "CloudEvents 1.0 JSON must round-trip byte-for-byte for {}",
            event.kind
        );

        let legacy = event.to_legacy().expect("event converts to legacy shape");
        let legacy_json =
            serde_json::to_string(&legacy).expect("LegacyEvent serializes back to JSON");
        let back: cevt::Event = cevt::Event::from_legacy(
            serde_json::from_str(&legacy_json).expect("LegacyEvent parses from JSON"),
        );
        assert_eq!(back, *event);
        assert_eq!(
            serde_json::to_string(&back.to_legacy().expect("event converts back to legacy"))
                .expect("LegacyEvent serializes"),
            legacy_json,
            "legacy round-trip must preserve exact bytes for {}",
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

/// An applied pass with an events file of its own: only such a run has event lines.
fn run_converge(extra_args: &[&str], wire_env: Option<&str>) -> Output {
    static RUNS: AtomicUsize = AtomicUsize::new(0);
    let run = format!("wire-{}", RUNS.fetch_add(1, Ordering::Relaxed));
    let dir = cli::scratch(&format!("{run}-events"));
    let file = dir.join("events.jsonl");
    let mut args = vec!["--apply", "--events-out", file.to_str().expect("utf-8")];
    args.extend(extra_args);
    let env: Vec<_> = wire_env
        .map(|value| ("CZFS_EVENTS_WIRE", value))
        .into_iter()
        .collect();
    let (output, _) = cli::converge(&run, &args, &env, &cli::WORKING);
    std::fs::remove_dir_all(&dir).expect("cleanup");
    output
}

fn stderr_event_lines(output: &Output) -> Vec<String> {
    String::from_utf8_lossy(&output.stderr)
        .lines()
        .filter(|line| line.starts_with('{'))
        .map(str::to_owned)
        .collect()
}

#[test]
fn stderr_events_default_cloud_events_and_legacy_opt_in_round_trip() {
    let default = run_converge(&[], None);
    assert_eq!(default.status.code(), Some(0), "{default:?}");
    let default_lines = stderr_event_lines(&default);
    assert!(!default_lines.is_empty(), "default run emits events");
    let mut default_seqs = Vec::new();
    for line in &default_lines {
        let value: serde_json::Value =
            serde_json::from_str(line).expect("default line parses as JSON value");
        assert_eq!(value["specversion"], "1.0", "{line}");
        let event: cevt::Event =
            serde_json::from_str(line).expect("default stderr line parses as cevt::Event");
        default_seqs.push(event.seq);
    }
    assert!(
        default_seqs.windows(2).all(|pair| pair[0] < pair[1]),
        "default seq is strictly increasing: {default_seqs:?}"
    );

    let legacy = run_converge(&["--events-wire", "legacy"], None);
    assert_eq!(legacy.status.code(), Some(0), "{legacy:?}");
    let legacy_lines = stderr_event_lines(&legacy);
    assert_eq!(legacy_lines.len(), default_lines.len());
    let mut legacy_seqs = Vec::new();
    // Successive process runs stamp `now()` separately, so align the
    // clock by carrying the legacy run's timestamp into the default
    // cloud event before the byte comparison; every other field must match.
    for (legacy_line, default_line) in legacy_lines.iter().zip(&default_lines) {
        let legacy_event: cevt::LegacyEvent =
            serde_json::from_str(legacy_line).expect("legacy line parses as LegacyEvent");
        assert_eq!(
            serde_json::to_string(&legacy_event).expect("legacy re-serializes"),
            *legacy_line,
            "legacy line re-serializes byte-identically"
        );
        let cloud_event: cevt::Event =
            serde_json::from_str(default_line).expect("default line parses as cevt::Event");
        let mut aligned = cloud_event.clone();
        aligned.at = cevt::Event::from_legacy(legacy_event.clone()).at;
        let back = aligned.to_legacy().expect("cloud event converts to legacy");
        assert_eq!(
            serde_json::to_string(&back).expect("legacy serializes"),
            *legacy_line,
            "default cloud event round-trips to the explicit legacy line for the same event"
        );
        legacy_seqs.push(legacy_event.seq);
    }
    assert_eq!(legacy_seqs, default_seqs, "seq order matches");

    // The env fallback selects the legacy shape.
    let via_env_legacy = run_converge(&[], Some("legacy"));
    assert_eq!(via_env_legacy.status.code(), Some(0), "{via_env_legacy:?}");
    let via_env_legacy_lines = stderr_event_lines(&via_env_legacy);
    assert!(
        !via_env_legacy_lines.is_empty(),
        "env legacy run emits events"
    );
    for line in &via_env_legacy_lines {
        let legacy_event: cevt::LegacyEvent =
            serde_json::from_str(line).expect("env legacy line parses as LegacyEvent");
        assert_eq!(
            serde_json::to_string(&legacy_event).expect("legacy re-serializes"),
            *line,
            "env legacy line re-serializes byte-identically"
        );
    }

    // The flag wins over the environment.
    let flag_cloud_over_env_legacy =
        run_converge(&["--events-wire", "cloud_events"], Some("legacy"));
    assert_eq!(
        flag_cloud_over_env_legacy.status.code(),
        Some(0),
        "{flag_cloud_over_env_legacy:?}"
    );
    for line in stderr_event_lines(&flag_cloud_over_env_legacy) {
        let value: serde_json::Value =
            serde_json::from_str(&line).expect("flag-wins cloud line parses as JSON value");
        assert_eq!(value["specversion"], "1.0", "{line}");
        let _: cevt::Event =
            serde_json::from_str(&line).expect("flag-wins cloud line parses as cevt::Event");
    }

    let flag_over_env = run_converge(&["--events-wire", "legacy"], Some("cloud_events"));
    assert_eq!(flag_over_env.status.code(), Some(0), "{flag_over_env:?}");
    for line in stderr_event_lines(&flag_over_env) {
        let legacy_event: cevt::LegacyEvent =
            serde_json::from_str(&line).expect("flag-wins line parses as legacy");
        assert_eq!(
            serde_json::to_string(&legacy_event).expect("legacy re-serializes"),
            line
        );
    }

    // The `cloud-events` alias also selects the CloudEvents shape.
    let alias = run_converge(&["--events-wire", "cloud-events"], None);
    assert_eq!(alias.status.code(), Some(0), "{alias:?}");
    let alias_lines = stderr_event_lines(&alias);
    assert!(!alias_lines.is_empty(), "alias run emits events");
    for line in &alias_lines {
        let value: serde_json::Value =
            serde_json::from_str(line).expect("alias cloud line parses as JSON value");
        assert_eq!(value["specversion"], "1.0", "{line}");
        let _: cevt::Event =
            serde_json::from_str(line).expect("alias cloud line parses as cevt::Event");
    }

    let bogus = run_converge(&["--events-wire", "bogus"], None);
    assert_eq!(bogus.status.code(), Some(2), "{bogus:?}");
    assert!(
        String::from_utf8_lossy(&bogus.stderr)
            .contains("czfs: events wire must be legacy or cloud_events"),
        "{}",
        String::from_utf8_lossy(&bogus.stderr)
    );
}
