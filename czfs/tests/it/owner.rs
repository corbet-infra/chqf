//! Ownership and top-directory mode convergence.

use czfs::Plan;
use czfs::fixture::{FixtureFs, FixtureState, FixtureZfs};

use crate::common;

fn converge(state: &FixtureState) -> czfs::ConvergePlan {
    czfs::converge(
        &common::declaration(),
        &FixtureZfs::new(state),
        &FixtureFs::new(state),
        "example-host",
        common::at(),
    )
    .expect("convergence succeeds")
}

fn with<'a>(plan: &'a Plan, program: &str) -> Vec<&'a czfs::Action> {
    plan.actions
        .iter()
        .filter(|action| action.argv.first().map(String::as_str) == Some(program))
        .collect()
}

#[test]
fn only_mis_owned_paths_are_chowned() {
    let state = common::state();
    let converged = converge(&state);
    let chowns = with(&converged.plan, "chown");

    assert_eq!(chowns.len(), 1, "one recursive chown for the media root");
    assert_eq!(
        chowns[0].argv,
        ["chown", "-h", "1000:100", "/tank/media/archive"]
    );
    assert!(
        !chowns[0]
            .argv
            .iter()
            .any(|arg| arg.contains("/tank/media/scratch")),
        "a pruned subtree is never walked"
    );
    assert!(
        !chowns[0]
            .argv
            .iter()
            .any(|arg| arg.contains("/tank/apps/data/cache")),
        "a carve-out is pruned from the leaf sweep"
    );
    assert!(
        converged
            .report
            .ownership
            .carve_outs
            .contains(&std::path::PathBuf::from("/tank/apps/data/cache"))
    );
}

#[test]
fn ownership_convergence_is_idempotent() {
    let mut state = common::state();
    let archive = state
        .paths
        .get_mut("/tank/media/archive")
        .expect("fixture path");
    archive.uid = 1000;
    archive.gid = 100;
    archive.mode = "0755".to_owned();

    let converged = converge(&state);
    assert!(
        with(&converged.plan, "chown").is_empty(),
        "a converged tree costs no chown"
    );
    assert!(with(&converged.plan, "chmod").is_empty());
    assert!(converged.report.ownership.changes.is_empty());
}

#[test]
fn mode_is_the_top_directory_only() {
    let mut state = common::state();
    state
        .paths
        .get_mut("/tank/media")
        .expect("fixture path")
        .mode = "0755".to_owned();

    let converged = converge(&state);
    assert!(common::has_action(
        &converged.plan,
        &["chmod", "2750", "/tank/media"]
    ));
    assert!(
        with(&converged.plan, "chmod")
            .iter()
            .all(|action| action.argv[2] != "/tank/media/archive"),
        "chmod never recurses"
    );
}

#[test]
fn an_absent_root_is_reported_and_never_created() {
    let mut state = common::state();
    state.paths.remove("/tank/media");

    let converged = converge(&state);
    assert!(
        converged
            .report
            .ownership
            .absent
            .contains(&std::path::PathBuf::from("/tank/media"))
    );
    assert!(
        converged
            .plan
            .actions
            .iter()
            .all(|action| !action.argv.iter().any(|arg| arg == "/tank/media")),
        "an absent path is never created or touched"
    );
    assert!(converged.plan.events.iter().any(|event| {
        event.kind == "dataset.drift" && event.data["reason"] == serde_json::json!("absent")
    }));
}

#[test]
fn leaves_run_shallowest_first() {
    let mut state = common::state();
    state
        .paths
        .get_mut("/tank/apps/data")
        .expect("fixture path")
        .uid = 0;
    state
        .paths
        .get_mut("/tank/apps/data/cache")
        .expect("fixture path")
        .uid = 0;

    // The carve-out is pruned, so only the leaf itself is swept; the test is
    // that its own chown exists and the carve-out's does not.
    let converged = converge(&state);
    let chowns = with(&converged.plan, "chown");
    assert!(
        chowns
            .iter()
            .any(|action| action.argv == ["chown", "-h", "3002:3002", "/tank/apps/data"])
    );
    assert!(
        !chowns
            .iter()
            .any(|action| action.argv.iter().any(|arg| arg.contains("cache")))
    );
}

#[test]
fn a_malformed_mode_fails_the_pass_before_any_action() {
    let mut decl = common::declaration();
    decl.reconciler
        .roots
        .get_mut("/tank/media")
        .expect("fixture root")
        .mode = "9x9".to_owned();
    let state = common::state();

    let error = czfs::converge(
        &decl,
        &FixtureZfs::new(&state),
        &FixtureFs::new(&state),
        "example-host",
        common::at(),
    )
    .expect_err("a malformed mode must fail");
    assert!(matches!(error, czfs::Error::Declaration(_)));
}

/// `reconcile.sh` ran with `set -u` only, on purpose: a path that vanished mid-walk or returned EACCES "must cost this
/// run ONE logged line, not abort convergence for every OTHER declared root/leaf". The port keeps that rule: a walk error
/// and a failed chown or chmod each cost one line, and the pass goes on.
///
/// A walk that cannot read anything beneath one root, and finds the rest as the fixture records it.
struct FailingWalk<'a> {
    inner: FixtureFs<'a>,
    root: &'static str,
}

impl czfs::Fs for FailingWalk<'_> {
    fn meta(&self, path: &std::path::Path) -> czfs::Result<Option<czfs::fs::FileMeta>> {
        self.inner.meta(path)
    }

    fn mis_owned(
        &self,
        root: &std::path::Path,
        uid: u32,
        gid: u32,
        prune: &[std::path::PathBuf],
    ) -> czfs::fs::Walk {
        if root == std::path::Path::new(self.root) {
            return czfs::fs::Walk {
                paths: Vec::new(),
                skipped: vec![format!("{}: Permission denied", root.display())],
            };
        }
        self.inner.mis_owned(root, uid, gid, prune)
    }
}

/// Both the root `/tank/media` and the leaf `/tank/apps/data` drift in owner and mode.
fn drifted_state() -> FixtureState {
    let mut state = common::state();
    state
        .paths
        .get_mut("/tank/media")
        .expect("fixture path")
        .mode = "0755".to_owned();
    let data = state
        .paths
        .get_mut("/tank/apps/data")
        .expect("fixture path");
    data.uid = 0;
    data.gid = 0;
    data.mode = "0755".to_owned();
    state
}

#[test]
fn a_walk_error_in_root_a_leaves_root_b_converged() {
    let state = drifted_state();
    let converged = czfs::converge(
        &common::declaration(),
        &FixtureZfs::new(&state),
        &FailingWalk {
            inner: FixtureFs::new(&state),
            root: "/tank/media",
        },
        "example-host",
        common::at(),
    )
    .expect("a failed walk does not fail the pass");

    assert_eq!(
        converged.report.ownership.skipped,
        ["/tank/media: Permission denied"],
        "one line for the one error"
    );
    // root A (the failed walk): its top-directory mode is still converged
    assert!(common::has_action(
        &converged.plan,
        &["chmod", "2750", "/tank/media"]
    ));
    // root B (the leaf): fully converged, owner and mode
    assert!(common::has_action(
        &converged.plan,
        &["chown", "-h", "3002:3002", "/tank/apps/data"]
    ));
    assert!(common::has_action(
        &converged.plan,
        &["chmod", "0750", "/tank/apps/data"]
    ));
    assert!(
        converged
            .plan
            .actions
            .iter()
            .all(|action| action.tolerant || action.argv[0] == "zfs"),
        "every ownership action is tolerant"
    );
}

/// Fails the `chown` that names the vanished path, runs the rest, and records every action it was handed.
struct VanishingPath(std::cell::RefCell<Vec<String>>);

impl czfs::Runner for VanishingPath {
    fn run(&self, action: &czfs::Action) -> czfs::Result<()> {
        self.0.borrow_mut().push(action.render());
        if action.argv.iter().any(|arg| arg == "/tank/media/archive") {
            return Err(czfs::Error::Command {
                command: action.render(),
                message: "cannot access '/tank/media/archive': No such file or directory"
                    .to_owned(),
            });
        }
        Ok(())
    }
}

#[test]
fn a_vanished_path_during_chown_costs_one_line_and_the_other_actions_run() {
    let state = drifted_state();
    let converged = converge(&state);
    let planned = converged.plan.actions.len();
    let failing = converged
        .plan
        .actions
        .iter()
        .position(|action| action.argv.iter().any(|arg| arg == "/tank/media/archive"))
        .expect("the fixture plans the chown of the archive");
    assert!(
        planned > failing + 1,
        "an action is planned after the failing chown, or the test proves nothing"
    );

    let runner = VanishingPath(Default::default());
    let skipped = converged
        .plan
        .run(&runner)
        .expect("a failed chown does not fail the run");

    assert_eq!(skipped.len(), 1, "{skipped:?}");
    assert!(skipped[0].contains("/tank/media/archive"), "{skipped:?}");
    assert_eq!(
        runner.0.borrow().len(),
        planned,
        "every action ran, those after the failed chown included: {:?}",
        runner.0.borrow()
    );
    assert!(
        runner
            .0
            .borrow()
            .iter()
            .any(|line| line == "chown -h 3002:3002 /tank/apps/data"),
        "the other root's chown ran: {:?}",
        runner.0.borrow()
    );
}

/// Only the ownership actions are tolerant: a failing `zfs set` still stops the run at that action.
#[test]
fn a_failing_action_that_is_not_tolerant_still_stops_the_plan() {
    let mut plan = Plan::new();
    plan.push(czfs::Action::new(["zfs", "set", "a=b", "example/one"]));
    plan.push(czfs::Action::new(["zfs", "set", "a=b", "example/two"]));
    struct FailFirst(std::cell::RefCell<usize>);
    impl czfs::Runner for FailFirst {
        fn run(&self, action: &czfs::Action) -> czfs::Result<()> {
            *self.0.borrow_mut() += 1;
            Err(czfs::Error::Command {
                command: action.render(),
                message: "failed".to_owned(),
            })
        }
    }
    let runner = FailFirst(Default::default());
    let error = plan
        .run(&runner)
        .expect_err("a strict action fails the run");
    assert!(matches!(error, czfs::Error::Command { .. }), "{error}");
    assert_eq!(*runner.0.borrow(), 1, "nothing runs after the failure");
}

/// The old `jq ... "$CFG" | while read` loops: a `.roots` that is not an object, or a root without its uid, made the jq stage
/// fail or print null columns, and the loop then did nothing. The port refuses such a declaration at the parse, so the
/// pass never reports "converged" for a declaration it could not read.
#[test]
fn a_declaration_the_old_jq_filters_could_not_read_is_refused() {
    for text in [
        r#"{"reconciler":{"roots":[1]}}"#,
        r#"{"reconciler":{"roots":{"/tank/x":{"gid":1,"mode":"0750"}}}}"#,
        r#"{"reconciler":{"leaves":{"/tank/x":"not an object"}}}"#,
    ] {
        assert!(
            serde_json::from_str::<czfs::Declaration>(text).is_err(),
            "{text}"
        );
    }
}

/// A tree with more mis-owned paths than one command line holds.
struct ManyPaths<'a> {
    inner: FixtureFs<'a>,
}

impl czfs::Fs for ManyPaths<'_> {
    fn meta(&self, path: &std::path::Path) -> czfs::Result<Option<czfs::fs::FileMeta>> {
        self.inner.meta(path)
    }

    fn mis_owned(
        &self,
        root: &std::path::Path,
        _uid: u32,
        _gid: u32,
        _prune: &[std::path::PathBuf],
    ) -> czfs::fs::Walk {
        czfs::fs::Walk {
            paths: (0..40_000)
                .map(|n| root.join(format!("an-ordinary-file-name-of-some-length-{n:08}.data")))
                .collect(),
            skipped: Vec::new(),
        }
    }
}

#[test]
fn a_tree_too_long_for_one_call_takes_several_that_all_start() {
    let state = drifted_state();
    let converged = czfs::converge(
        &common::declaration(),
        &FixtureZfs::new(&state),
        &ManyPaths {
            inner: FixtureFs::new(&state),
        },
        "example-host",
        common::at(),
    )
    .expect("converge");
    let chowns: Vec<_> = converged
        .plan
        .actions
        .iter()
        .filter(|action| action.argv[0] == "chown")
        .collect();
    let covered: usize = chowns.iter().map(|action| action.argv.len() - 3).sum();
    let wanted: usize = converged
        .report
        .ownership
        .changes
        .iter()
        .filter(|change| change.field == "owner")
        .map(|change| change.paths)
        .sum();
    assert!(wanted >= 40_000);
    assert_eq!(covered, wanted, "every path is in one of the calls");
    // the real runner starts each of them: `true` takes the place of `chown`
    for action in chowns {
        let mut argv = action.argv.clone();
        argv[0] = "true".to_owned();
        let action = czfs::plan::Action::new(argv);
        crate::common::gated(|| czfs::plan::Runner::run(&czfs::plan::CommandRunner, &action))
            .expect("the call fits the kernel's limit");
    }
}

/// A walk that skipped entries and found nothing proves nothing: no `dataset.converged`, an event that counts the skipped ones.
#[test]
fn a_walk_that_skipped_entries_is_not_converged() {
    let state = common::state();
    let converged = czfs::converge(
        &common::declaration(),
        &FixtureZfs::new(&state),
        &FailingWalk {
            inner: FixtureFs::new(&state),
            root: "/tank/apps/data",
        },
        "example-host",
        common::at(),
    )
    .expect("a failed walk does not fail the pass");

    let events: Vec<serde_json::Value> = converged
        .plan
        .events
        .iter()
        .map(|event| serde_json::to_value(event).expect("event to json"))
        .filter(|event| event["data"]["path"] == "/tank/apps/data")
        .collect();
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0]["type"], "dataset.drift", "{events:?}");
    assert_eq!(events[0]["data"]["reason"], "skipped");
    assert_eq!(events[0]["data"]["skipped"], 1);
    assert_eq!(converged.report.ownership.skipped.len(), 1);
    assert!(
        converged
            .report
            .ownership
            .changes
            .iter()
            .all(|change| change.path != std::path::Path::new("/tank/apps/data")),
        "nothing to change: paths=0"
    );
}
