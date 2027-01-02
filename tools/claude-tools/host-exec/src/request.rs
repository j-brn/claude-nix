//! Parsing and validation of a client request.

use host_prompt::MARK;
use host_service::{json_string, printable};
use serde::Deserialize;

const MAX_CMD: usize = 1000;
const MAX_CWD: usize = 300;
const MAX_ENTRIES: usize = 4;
// With the mark, the widest row the terminal prompt shows whole at 80 columns.
pub(crate) const WRAP: usize = 71;

#[derive(Clone, Copy)]
pub(crate) enum Refusal {
    ControlChar,
    Length,
    Reason,
    CwdLength,
    CwdOutside,
    CwdMissing,
    Json,
    Denied,
    Refused,
    Unlocking,
    NoTerminal,
    Gone,
    Connections,
    Name,
    Grant,
    GrantUnshown,
    GrantExists,
    GrantCancelled,
    NotGranted,
}

impl Refusal {
    pub(crate) fn describe(self, git_root: &str) -> (&'static str, String) {
        match self {
            Self::ControlChar => (
                "control-char",
                "cmd and cwd must be printable ASCII on one line".into(),
            ),
            Self::Length => (
                "length",
                "cmd must be 1 to 1000 characters and the request at most 4096 bytes".into(),
            ),
            Self::Reason => (
                "bad-reason",
                "the reason must be 10 to 120 printable ASCII characters on one line, \
                 with no space at either end and no two in a row"
                    .into(),
            ),
            Self::CwdLength => ("cwd-length", "cwd longer than 300 characters".into()),
            Self::CwdOutside => (
                "cwd-outside",
                format!("cwd not shared with host; cd into {git_root}"),
            ),
            // Same reply as CwdOutside, so the jail cannot probe which host paths exist.
            Self::CwdMissing => (
                "cwd-missing",
                format!("cwd not shared with host; cd into {git_root}"),
            ),
            Self::Json => ("json", "malformed request".into()),
            Self::Denied => ("denied", "denied or not answered in time".into()),
            Self::Refused => ("refused", "refused, another host prompt is open".into()),
            Self::Unlocking => (
                "unlock-screen",
                "refused, the vault's unlock screen is still open; repeat the request once it has \
                 closed"
                    .into(),
            ),
            Self::NoTerminal => (
                "no-terminal",
                "undecided, no terminal could answer the prompt in time".into(),
            ),
            Self::Gone => ("gone", "client left during the prompt".into()),
            Self::Name => (
                "bad-name",
                "the name must be 1 to 32 of a-z, 0-9 and -, and not start with -".into(),
            ),
            Self::Connections => ("connections", "too many open connections".into()),
            Self::Grant => (
                "bad-grant",
                "a grant takes 1 to 1440 minutes and at most 4 different commands and 4 jobs of \
                 different names, with 1 to 9 runs each"
                    .into(),
            ),
            Self::GrantUnshown => (
                "no-terminal",
                "undecided, no terminal could answer the prompt in time, or none could show it and \
                 no dialog could show it whole"
                    .into(),
            ),
            Self::GrantExists => (
                "grant-exists",
                "there is an away grant already; revoke it first".into(),
            ),
            Self::GrantCancelled => (
                "cancelled",
                "not granted, a revoke or another grant came first".into(),
            ),
            Self::NotGranted => ("not-granted", "not in the away grant; /back ends it".into()),
        }
    }
}

/// One request line of a client.
#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum Request {
    Job(JobRequest),
    Command(HostCommand),
    Grant(GrantRequest),
}

/// What `jail-job` asks for.
#[derive(Deserialize)]
#[serde(tag = "job", rename_all = "lowercase", deny_unknown_fields)]
pub(crate) enum JobRequest {
    Start {
        name: String,
        cmd: String,
        cwd: String,
        #[serde(default)]
        reason: String,
    },
    // With braces, since serde ignores unknown fields beside a tag without content.
    List {},
    Logs {
        name: String,
        lines: usize,
    },
    Stop {
        name: String,
    },
}

/// What `host-run --grant` asks for.
#[derive(Deserialize)]
#[serde(tag = "grant", rename_all = "lowercase", deny_unknown_fields)]
pub(crate) enum GrantRequest {
    Request(GrantTerms),
    Revoke {},
}

/// What a grant allows, for how long and why.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GrantTerms {
    pub(crate) mode: Mode,
    pub(crate) minutes: u32,
    #[serde(default)]
    pub(crate) reason: String,
    pub(crate) commands: Vec<GrantCommand>,
    #[serde(default)]
    pub(crate) jobs: Vec<GrantJob>,
}

impl GrantTerms {
    /// Whether the numbers are allowed and no command and no job's name is there twice.
    pub(crate) fn is_within_limits(&self) -> bool {
        let Self { commands, jobs, .. } = self;

        (1..=1440).contains(&self.minutes)
            && commands.len() <= MAX_ENTRIES
            && jobs.len() <= MAX_ENTRIES
            && self.runs().all(|runs| (1..=9).contains(&runs))
            && !commands.iter().enumerate().any(|(i, c)| {
                commands[..i]
                    .iter()
                    .any(|other| other.cmd == c.cmd && other.cwd == c.cwd)
            })
            && !jobs
                .iter()
                .enumerate()
                .any(|(i, j)| jobs[..i].iter().any(|other| other.name == j.name))
    }

    /// How often each command and each job may run.
    pub(crate) fn runs(&self) -> impl Iterator<Item = u32> {
        self.commands
            .iter()
            .map(|c| c.runs)
            .chain(self.jobs.iter().map(|j| j.runs))
    }

    /// What the log says about it, in one line for the whole and one for each entry.
    pub(crate) fn log_lines(&self) -> Vec<String> {
        let mode = match self.mode {
            Mode::Attended => "attended",
            Mode::Away => "away",
        };
        let whole = format!(
            "mode={mode} minutes={} commands={} jobs={} reason={}",
            self.minutes,
            self.commands.len(),
            self.jobs.len(),
            json_string(&self.reason)
        );
        let commands = self.commands.iter().map(|GrantCommand { cmd, cwd, runs }| {
            format!(
                "runs={runs} cwd={} cmd={}",
                json_string(cwd),
                json_string(cmd)
            )
        });
        let jobs = self.jobs.iter().map(|job| {
            format!(
                "job={} runs={} cwd={} cmd={}",
                job.name,
                job.runs,
                json_string(&job.cwd),
                json_string(&job.cmd)
            )
        });

        [whole].into_iter().chain(commands).chain(jobs).collect()
    }

    /// Whether it allows nothing, which needs no yes.
    pub(crate) fn is_empty(&self) -> bool {
        self.commands.is_empty() && self.jobs.is_empty()
    }
}

/// Whether the user is there to be asked for what the grant does not allow.
#[derive(Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Mode {
    Attended,
    Away,
}

/// A command to approve ahead, the directory it is to run in and how often it may run.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GrantCommand {
    pub(crate) cmd: String,
    pub(crate) cwd: String,
    pub(crate) runs: u32,
}

/// A job to approve ahead, the directory it is to run in and how often it may start.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GrantJob {
    pub(crate) name: String,
    pub(crate) cmd: String,
    pub(crate) cwd: String,
    pub(crate) runs: u32,
}

/// A shell string, the directory it is to run in and the session's reason.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct HostCommand {
    pub(crate) cmd: String,
    pub(crate) cwd: String,
    // Without one the request gets the refusal that states the rule, not "malformed request".
    #[serde(default)]
    pub(crate) reason: String,
}

/// What is wrong with a command by its text alone.
pub(crate) fn validate(cmd: &str, cwd: &str, reason: &str) -> Result<(), Refusal> {
    if !printable(cmd.as_bytes()) || !printable(cwd.as_bytes()) {
        Err(Refusal::ControlChar)
    } else if cmd.is_empty() || cmd.len() > MAX_CMD {
        Err(Refusal::Length)
    } else if !valid_reason(reason) {
        Err(Refusal::Reason)
    } else if cwd.len() > MAX_CWD {
        Err(Refusal::CwdLength)
    } else if !cwd.starts_with('/') {
        Err(Refusal::CwdOutside)
    } else {
        Ok(())
    }
}

pub(crate) fn parse(line: &[u8]) -> Result<Request, Refusal> {
    // A derived struct would also accept its fields as a JSON array.
    if !line.trim_ascii_start().starts_with(b"{") {
        return Err(Refusal::Json);
    }

    serde_json::from_slice(line).map_err(|_| Refusal::Json)
}

pub(crate) fn valid_reason(reason: &str) -> bool {
    printable(reason.as_bytes())
        && (10..=120).contains(&reason.len())
        && reason.trim() == reason
        && !reason.contains("  ")
}

/// ASCII `text` in rows that each begin with [`MARK`].
pub(crate) fn wrap(text: &str) -> String {
    text.as_bytes()
        .chunks(WRAP)
        .map(|row| format!("{MARK}{}", String::from_utf8_lossy(row)))
        .collect::<Vec<_>>()
        .join("\n")
}
