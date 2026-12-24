//! Dataset shape convergence.

use czfs::Plan;
use czfs::fixture::{FixtureFs, FixtureZfs};

use crate::common;

fn converge(state: &czfs::fixture::FixtureState) -> czfs::ConvergePlan {
    czfs::converge(
        &common::declaration(),
        &FixtureZfs::new(state),
        &FixtureFs::new(state),
        "example-host",
        common::at(),
    )
    .expect("convergence succeeds")
}

fn sets(plan: &Plan) -> Vec<&czfs::Action> {
    plan.actions
        .iter()
        .filter(|action| action.argv.first().map(String::as_str) == Some("zfs"))
        .collect()
}

#[test]
fn only_the_drifted_properties_are_set() {
    let state = common::state();
    let converged = converge(&state);

    assert!(common::has_action(
        &converged.plan,
        &["zfs", "set", "recordsize=32K", "tank/apps/data"]
    ));
    assert!(
        !sets(&converged.plan)
            .iter()
            .any(|action| action.argv[2].starts_with("compression=")
                && action.argv[3] == "tank/apps/data"),
        "compression already matched and must not be set"
    );
    assert!(
        !sets(&converged.plan).iter().any(
            |action| action.argv[2].starts_with("atime=") && action.argv[3] == "tank/apps/data"
        ),
        "atime already matched locally and must not be set"
    );

    let changes: Vec<_> = converged
        .report
        .shape
        .property_changes
        .iter()
        .filter(|change| change.dataset == "tank/apps/data")
        .collect();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].property, "recordsize");
    assert_eq!(changes[0].current.as_deref(), Some("128K"));
    assert_eq!(changes[0].desired, "32K");

    assert!(converged.plan.events.iter().any(|event| {
        event.kind == "dataset.drift" && event.subject == cdrv::Subject::dataset("tank/apps/data")
    }));
}

#[test]
fn a_clean_dataset_reports_converged_and_plans_nothing() {
    let state = common::state();
    let converged = converge(&state);

    assert!(
        !sets(&converged.plan)
            .iter()
            .any(|action| action.argv[3] == "tank/media"),
        "tank/media already matches its class"
    );
    assert!(converged.plan.events.iter().any(|event| {
        event.kind == "dataset.converged" && event.subject == cdrv::Subject::dataset("tank/media")
    }));
}

#[test]
fn reconcile_children_applies_the_class_recursively() {
    let state = common::state();
    let converged = converge(&state);

    assert!(common::has_action(
        &converged.plan,
        &["zfs", "set", "recordsize=1M", "tank/media/archive"]
    ));
    assert!(
        !sets(&converged.plan)
            .iter()
            .any(|action| action.argv[2].starts_with("compression=")
                && action.argv[3] == "tank/media/archive")
    );
}

#[test]
fn a_declared_dataset_that_is_absent_is_reported_never_created() {
    let mut state = common::state();
    state.datasets.datasets.remove("tank/apps/data");
    let converged = converge(&state);

    assert_eq!(converged.report.shape.missing, vec!["tank/apps/data"]);
    assert!(
        !converged
            .plan
            .actions
            .iter()
            .any(|action| action.argv.iter().any(|arg| arg.contains("tank/apps/data"))),
        "convergence never creates a dataset"
    );
    assert!(converged.plan.events.iter().any(|event| {
        event.kind == "dataset.drift" && event.data["reason"] == serde_json::json!("missing")
    }));
}

#[test]
fn equal_sizes_in_another_unit_are_not_drift() {
    let mut state = common::state();
    let data = state
        .datasets
        .datasets
        .get_mut("tank/apps/data")
        .expect("fixture dataset");
    let recordsize = data
        .properties
        .get_mut("recordsize")
        .expect("fixture property");
    recordsize.value = "32768".to_owned();
    recordsize.source = Some("local".to_owned());

    let converged = converge(&state);
    assert!(
        converged
            .report
            .shape
            .property_changes
            .iter()
            .all(|change| change.dataset != "tank/apps/data")
    );
}

#[test]
fn an_inherited_property_is_set_so_the_dataset_owns_it() {
    let mut state = common::state();
    let data = state
        .datasets
        .datasets
        .get_mut("tank/apps/data")
        .expect("fixture dataset");
    let compression = data
        .properties
        .get_mut("compression")
        .expect("fixture property");
    compression.source = Some("inherited from tank/apps".to_owned());

    let converged = converge(&state);
    assert!(common::has_action(
        &converged.plan,
        &["zfs", "set", "compression=zstd", "tank/apps/data"]
    ));
}

#[test]
fn an_undeclared_class_is_a_declaration_error() {
    let mut decl = common::declaration();
    let dataset = decl
        .datasets
        .get_mut("tank/apps/data")
        .expect("fixture dataset");
    dataset.class = Some("typo".to_owned());

    let state = common::state();
    let error = czfs::converge(
        &decl,
        &FixtureZfs::new(&state),
        &FixtureFs::new(&state),
        "example-host",
        common::at(),
    )
    .expect_err("an undeclared class must fail");
    assert!(matches!(error, czfs::Error::Declaration(_)));
}

/// One dataset whose class declares `property = desired`, against what `zfs get -j -p` reports: the planned `zfs set` calls.
fn planned(property: &str, desired: &str, value: &str, source: &str) -> Vec<String> {
    let decl: czfs::Declaration = serde_json::from_value(serde_json::json!({
        "classes": { "c": { "properties": { property: desired } } },
        "datasets": { "tank": { "class": "c" } },
    }))
    .expect("declaration");
    let state: czfs::fixture::FixtureState = serde_json::from_value(serde_json::json!({
        "datasets": { "datasets": { "tank": { "name": "tank", "type": "FILESYSTEM", "properties": {
            property: { "value": value, "source": { "type": source, "data": "-" } },
        } } } },
    }))
    .expect("state");
    let (plan, _) = czfs::shape::converge(
        &decl,
        &FixtureZfs::new(&state),
        &mut common::log(),
        common::at(),
    )
    .expect("shape");
    plan.actions.iter().map(czfs::Action::render).collect()
}

/// A second run changes nothing, whether zfs still calls the value a default or already local: `-p` writes "0" for a quota or
/// reservation that is "none" and "none" for a count limit.
#[test]
fn a_declared_none_is_not_set_again() {
    for (property, reported) in [
        ("quota", "0"),
        ("refquota", "0"),
        ("reservation", "0"),
        ("refreservation", "0"),
        ("filesystem_limit", "none"),
        ("snapshot_limit", "none"),
    ] {
        for source in ["DEFAULT", "LOCAL"] {
            let actions = planned(property, "none", reported, source);
            assert!(actions.is_empty(), "{property} {source}: {actions:?}");
        }
    }
}

#[test]
fn a_declared_quota_is_set_once_and_a_wrong_one_is_changed() {
    for property in ["quota", "refquota", "reservation", "refreservation"] {
        assert_eq!(
            planned(property, "10G", "0", "DEFAULT").len(),
            1,
            "{property}: unset"
        );
        assert!(
            planned(property, "10G", "10737418240", "LOCAL").is_empty(),
            "{property}: second run"
        );
        assert_eq!(
            planned(property, "none", "10737418240", "LOCAL").len(),
            1,
            "{property}: removed"
        );
    }
    for property in ["filesystem_limit", "snapshot_limit"] {
        assert_eq!(
            planned(property, "10", "none", "DEFAULT").len(),
            1,
            "{property}: unset"
        );
        assert!(
            planned(property, "10", "10", "LOCAL").is_empty(),
            "{property}: second run"
        );
    }
}

/// The plan of one dataset against a recorded `zfs get -j -p` answer of OpenZFS 2.4.5 (the pool's name is an example): no quota, refquota
/// or reservation set, `recordsize` 1048576.
fn planned_against_recording(properties: &[(&str, &str)]) -> Vec<String> {
    let wanted: std::collections::BTreeMap<_, _> = properties.iter().copied().collect();
    let decl: czfs::Declaration = serde_json::from_value(serde_json::json!({
        "classes": { "c": { "properties": wanted } },
        "datasets": { "tank": { "class": "c" } },
    }))
    .expect("declaration");
    let state = czfs::fixture::FixtureState {
        datasets: czfs::zfs::ZfsJson::parse(
            include_str!("../../fixtures/zfs-get-openzfs.json"),
            "zfs get -j",
        )
        .expect("the recording parses"),
        ..Default::default()
    };
    let (plan, _) = czfs::shape::converge(
        &decl,
        &FixtureZfs::new(&state),
        &mut common::log(),
        common::at(),
    )
    .expect("shape");
    plan.actions.iter().map(czfs::Action::render).collect()
}

#[test]
fn a_declared_none_against_the_recording_is_an_empty_plan() {
    let actions = planned_against_recording(&[
        ("quota", "none"),
        ("refquota", "none"),
        ("reservation", "none"),
        ("compression", "zstd"),
        ("recordsize", "1M"),
    ]);
    assert!(actions.is_empty(), "{actions:?}");
}

#[test]
fn a_real_quota_is_a_difference_in_both_directions() {
    // declared, not there
    assert_eq!(planned_against_recording(&[("quota", "10G")]).len(), 1);
    // there, declared none
    let actions = planned("quota", "none", "10737418240", "LOCAL");
    assert_eq!(actions.len(), 1, "{actions:?}");
}
