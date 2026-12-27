//! Fixtures shared by the integration tests.

use cdrv::{EventLog, Source, Timestamp};

use czfs::fixture::FixtureState;
use czfs::layout::{LayoutDecl, SfdiskTable};
use czfs::{Declaration, Plan};

/// A fixed clock so event ordering in tests is deterministic.
pub fn at() -> Timestamp {
    Timestamp::from_millis(1_760_000_000_000)
}

/// An event log for the synthetic host.
pub fn log() -> EventLog {
    EventLog::new("example-host", Source::from_name(Source::CZFS), 1)
}

/// The recorded host state.
pub fn state() -> FixtureState {
    serde_json::from_str(include_str!("../../fixtures/state.json")).expect("state fixture parses")
}

/// The `nixstorage`-style declaration.
pub fn declaration() -> Declaration {
    serde_json::from_str(include_str!("../../fixtures/declaration.json"))
        .expect("declaration fixture parses")
}

/// The declared disk layout.
pub fn layout() -> LayoutDecl {
    serde_json::from_str(include_str!("../../fixtures/layout.json")).expect("layout fixture parses")
}

/// The live partition table the layout is checked against.
pub fn sfdisk() -> SfdiskTable {
    SfdiskTable::parse(include_str!("../../fixtures/sfdisk.json")).expect("sfdisk fixture parses")
}

/// Every action's argv.
pub fn argvs(plan: &Plan) -> Vec<Vec<String>> {
    plan.actions
        .iter()
        .map(|action| action.argv.clone())
        .collect()
}

/// Whether the plan contains exactly this command.
pub fn has_action(plan: &Plan, argv: &[&str]) -> bool {
    plan.actions.iter().any(|action| action.argv == argv)
}

/// One process-wide lock from the write of a stub executable until the fork that runs it. A thread that forks while
/// another still holds a stub open for writing hands the child a copy of that descriptor, and the exec of the stub then
/// fails with ETXTBSY.
static EXEC_GATE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Write the stubs with `write` and spawn `command` under the lock, which is released at the fork; the caller owns the
/// child's standard streams.
pub fn spawn_gated(
    write: impl FnOnce(),
    command: &mut std::process::Command,
) -> std::process::Child {
    let gate = EXEC_GATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    write();
    let child = command.spawn().expect("spawn the gated command");
    drop(gate);
    child
}

/// Write the stub `script` at `path` and call `run` under the lock, for code that forks inside this process.
pub fn write_and_run(path: &std::path::Path, script: &str, run: impl FnOnce()) {
    use std::os::unix::fs::PermissionsExt as _;
    let _gate = EXEC_GATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    std::fs::write(path, script).expect("write the stub");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("stub mode");
    run();
}

/// Run `fork`, code that starts programs inside this process and writes no stub, under the lock: every start of a
/// program from a test goes through this gate, or it may carry off a stub that another test is writing.
pub fn gated<T>(fork: impl FnOnce() -> T) -> T {
    let _gate = EXEC_GATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    fork()
}

/// Write the stubs with `write`, spawn `command` and release the lock at the fork; then wait for the command.
pub fn run_gated(
    write: impl FnOnce(),
    command: &mut std::process::Command,
) -> std::process::Output {
    let child = spawn_gated(
        write,
        command
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped()),
    );
    child
        .wait_with_output()
        .expect("wait for the gated command")
}
