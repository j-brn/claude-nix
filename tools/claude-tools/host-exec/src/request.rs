//! Parsing and validation of a client request.

use host_prompt::MARK;
use host_service::printable;
use serde::Deserialize;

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
    NoTerminal,
    Gone,
    Connections,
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
            Self::NoTerminal => (
                "no-terminal",
                "undecided, no terminal could answer the prompt in time".into(),
            ),
            Self::Gone => ("gone", "client left during the prompt".into()),
            Self::Connections => ("connections", "too many open host-run connections".into()),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    pub(crate) cmd: String,
    pub(crate) cwd: String,
    // Without one the request gets the refusal that states the rule, not "malformed request".
    #[serde(default)]
    pub(crate) reason: String,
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
