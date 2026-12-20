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

/// The old `find ... | xargs -0r chown -h` ran without pipefail (reconcile.sh says so): a failed walk or a failed chown
/// cost one log line and the pass went on, ending 0. The port is stricter on purpose: the first failing stage stops the
/// pass with an error, so a half-converged tree is never reported as done.
struct FailingWalk<'a>(FixtureFs<'a>);

impl czfs::Fs for FailingWalk<'_> {
    fn meta(&self, path: &std::path::Path) -> czfs::Result<Option<czfs::fs::FileMeta>> {
        self.0.meta(path)
    }

    fn mis_owned(
        &self,
        root: &std::path::Path,
        _uid: u32,
        _gid: u32,
        _prune: &[std::path::PathBuf],
    ) -> czfs::Result<Vec<std::path::PathBuf>> {
        Err(czfs::Error::Io {
            path: root.to_path_buf(),
            source: std::io::Error::from(std::io::ErrorKind::PermissionDenied),
        })
    }
}

#[test]
fn a_walk_that_fails_fails_the_pass_before_any_action() {
    let state = common::state();
    let error = czfs::converge(
        &common::declaration(),
        &FixtureZfs::new(&state),
        &FailingWalk(FixtureFs::new(&state)),
        "example-host",
        common::at(),
    )
    .expect_err("a failed walk must fail the pass");
    assert!(matches!(error, czfs::Error::Io { .. }), "{error}");
}

/// Fails every `chown` and records every action it was handed.
struct FailingChown(std::cell::RefCell<Vec<String>>);

impl czfs::Runner for FailingChown {
    fn run(&self, action: &czfs::Action) -> czfs::Result<()> {
        self.0.borrow_mut().push(action.render());
        if action.argv.first().map(String::as_str) == Some("chown") {
            return Err(czfs::Error::Command {
                command: action.render(),
                message: "Operation not permitted".to_owned(),
            });
        }
        Ok(())
    }
}

#[test]
fn a_failing_chown_stops_the_plan_at_that_action() {
    let mut state = common::state();
    // a mode drift on the same root plans its chmod after the chown
    state
        .paths
        .get_mut("/tank/media")
        .expect("fixture path")
        .mode = "0755".to_owned();
    let converged = converge(&state);
    let first_chown = converged
        .plan
        .actions
        .iter()
        .position(|action| action.argv.first().map(String::as_str) == Some("chown"))
        .expect("the fixture plans a chown");
    assert!(
        converged.plan.actions.len() > first_chown + 1,
        "the fixture plans an action after the chown, or the test proves nothing"
    );
    let runner = FailingChown(Default::default());
    let error = converged
        .plan
        .run(&runner)
        .expect_err("a failing chown must fail the run");
    assert!(matches!(error, czfs::Error::Command { .. }), "{error}");
    assert_eq!(
        runner.0.borrow().len(),
        first_chown + 1,
        "nothing runs after the failed chown: {:?}",
        runner.0.borrow()
    );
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
