//! `czfs attach` with the volume's file system type taken from the call, for the
//! test that stands a tmpfs in for a FUSE mount (no `/dev/fuse` there). Not
//! shipped.

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [kind, source, pid, target] = args.as_slice() else {
        return ExitCode::from(64);
    };
    match czfs::attach::attach(source.as_ref(), pid, target.as_ref(), kind, |line| {
        println!("attach: {line}");
    }) {
        Ok(()) => ExitCode::SUCCESS,
        Err(refusal) => {
            eprintln!("attach: {}", refusal.message);
            ExitCode::from(refusal.code)
        }
    }
}
