//! Plans: the commands czfs would run, and the runners that run them.
//!
//! Every change czfs makes is an [`Action`], an argv it prints and, only with
//! `--apply`, hands to a [`Runner`]. Planning is therefore pure: a test (or a
//! dry run) inspects the actions and executes nothing.

use cdrv::Event;

use crate::error::{Error, Result};

/// One external command in a plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Action {
    /// The argv, program first.
    pub argv: Vec<String>,
    /// Whether a failure of this action is skipped rather than fatal: the
    /// pass logs it and goes on with the next action. Only the ownership
    /// actions are tolerant, as `reconcile.sh` was.
    pub tolerant: bool,
}

impl Action {
    /// An action from a program and its arguments.
    pub fn new<I, S>(argv: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            argv: argv.into_iter().map(Into::into).collect(),
            tolerant: false,
        }
    }

    /// An action whose failure costs one logged line, not the rest of the plan.
    pub fn tolerant<I, S>(argv: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            tolerant: true,
            ..Self::new(argv)
        }
    }

    /// [`render`](Self::render) for an error line: a call with many arguments
    /// names the first few and counts the rest.
    fn render_short(&self) -> String {
        const SHOWN: usize = 6;
        if self.argv.len() <= SHOWN {
            return self.render();
        }
        let shown = Self::new(self.argv[..SHOWN].iter().cloned()).render();
        format!("{shown} ... ({} more arguments)", self.argv.len() - SHOWN)
    }

    /// The action as a shell would word it.
    #[must_use]
    pub fn render(&self) -> String {
        self.argv
            .iter()
            .map(|arg| quote(arg))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

impl std::fmt::Display for Action {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.render())
    }
}

fn quote(arg: &str) -> String {
    let safe = !arg.is_empty()
        && arg.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(
                    byte,
                    b'_' | b'-' | b'.' | b'/' | b':' | b'=' | b'@' | b'%' | b'+' | b','
                )
        });
    if safe {
        arg.to_owned()
    } else {
        format!("'{}'", arg.replace('\'', "'\\''"))
    }
}

/// Executes one [`Action`].
pub trait Runner {
    /// Run the action, or report why it could not run.
    fn run(&self, action: &Action) -> Result<()>;
}

/// Runs actions as real processes.
#[derive(Debug, Clone, Copy, Default)]
pub struct CommandRunner;

impl Runner for CommandRunner {
    fn run(&self, action: &Action) -> Result<()> {
        let (program, args) = action
            .argv
            .split_first()
            .ok_or_else(|| Error::Refused("an empty action cannot be run".to_owned()))?;
        let output = std::process::Command::new(program)
            .args(args)
            .output()
            .map_err(|error| Error::Command {
                command: action.render_short(),
                message: format!("could not be started: {error}"),
            })?;
        if !output.status.success() {
            return Err(Error::Command {
                command: action.render_short(),
                message: failure(&output),
            });
        }
        Ok(())
    }
}

/// The exit status and the first lines of standard error of a failed command.
fn failure(output: &std::process::Output) -> String {
    const LINES: usize = 5;
    let stderr = String::from_utf8_lossy(&output.stderr);
    let mut lines: Vec<&str> = stderr.trim().lines().take(LINES + 1).collect();
    if lines.len() > LINES {
        lines[LINES] = "...";
    }
    format!("{}: {}", output.status, lines.join("\n"))
}

/// A plan: what czfs would do, and the events describing why.
#[derive(Debug, Clone, Default)]
pub struct Plan {
    /// The commands, in the order they must run.
    pub actions: Vec<Action>,
    /// The events the plan accounts for.
    pub events: Vec<Event>,
}

impl Plan {
    /// An empty plan.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Add one action.
    pub fn push(&mut self, action: Action) {
        self.actions.push(action);
    }

    /// Add one event.
    pub fn emit(&mut self, event: Event) {
        self.events.push(event);
    }

    /// Append another plan, keeping the order.
    pub fn absorb(&mut self, other: Self) {
        self.actions.extend(other.actions);
        self.events.extend(other.events);
    }

    /// Run every action in order through `runner`.
    ///
    /// A failing action stops the run, except a [tolerant](Action::tolerant)
    /// one: its error is returned as one line in the `Ok` list and the run
    /// goes on with the next action.
    pub fn run(&self, runner: &dyn Runner) -> Result<Vec<String>> {
        let mut skipped = Vec::new();
        for action in &self.actions {
            match runner.run(action) {
                Ok(()) => {}
                Err(error) if action.tolerant => skipped.push(error.to_string()),
                Err(error) => return Err(error),
            }
        }
        Ok(skipped)
    }
}

/// Run a command and return its standard output.
pub(crate) fn capture(argv: &[String]) -> Result<String> {
    let (program, args) = argv
        .split_first()
        .ok_or_else(|| Error::Refused("an empty command cannot be run".to_owned()))?;
    let output = std::process::Command::new(program)
        .args(args)
        .output()
        .map_err(|error| Error::command(argv, error.to_string()))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(Error::Command {
            command: Action::new(argv.iter().cloned()).render(),
            message: stderr.trim().to_owned(),
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}
