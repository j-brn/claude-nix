//! The format of a request to the launcher and its reply, and the rules for the names a task uses.

use std::path::Path;

use host_service::{json_string, printable, task};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// One request: a map with exactly one of these keys.
#[derive(Debug, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Request {
    Launch(Vec<Entry>),
    /// A map, because a derived empty struct would also accept `[]`.
    Status(Map<String, Value>),
    Name(String),
    /// The session slug of the child to nudge.
    Nudge(String),
    Grant(GrantRequest),
    /// A map for the same reason as `Status`.
    Revoke(Map<String, Value>),
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Entry {
    pub(crate) repo: String,
    pub(crate) brief: String,
    #[serde(default)]
    pub(crate) line: Option<String>,
    #[serde(default)]
    pub(crate) preset: Option<String>,
}

impl Entry {
    /// The name a reply gives the entry: its repository, with `+<line>` for a line session.
    pub(crate) fn name(&self) -> String {
        with_line(&self.repo, self.line.as_deref())
    }
}

/// Launches to approve ahead, for a number of minutes.
#[derive(Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct GrantRequest {
    pub(crate) mode: Mode,
    pub(crate) minutes: u32,
    pub(crate) launches: Vec<GrantEntry>,
}

/// What becomes of a launch that is not approved ahead: attended it asks the user, away it is
/// refused.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Mode {
    Attended,
    Away,
}

/// A child session to approve ahead and how often it may start.
#[derive(Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct GrantEntry {
    pub(crate) repo: String,
    #[serde(default)]
    pub(crate) line: Option<String>,
    #[serde(default)]
    pub(crate) preset: Option<String>,
    pub(crate) count: u32,
}

impl GrantEntry {
    /// The name a reply gives the entry, as [`Entry::name`].
    pub(crate) fn name(&self) -> String {
        with_line(&self.repo, self.line.as_deref())
    }
}

#[derive(Default, Serialize)]
pub(crate) struct Reply {
    pub(crate) started: Vec<String>,
    pub(crate) refused: Vec<Refused>,
}

#[derive(Serialize)]
pub(crate) struct Refused {
    pub(crate) repo: String,
    pub(crate) reason: &'static str,
}

impl Reply {
    /// The reply to a request that did the one thing `name` stands for.
    pub(crate) fn started(name: &str) -> Self {
        Self {
            started: vec![name.into()],
            refused: Vec::new(),
        }
    }

    /// A reply to a request that names no repository it could be attributed to.
    pub(crate) fn unattributed(reason: &'static str) -> Self {
        Self::refusing([""], reason)
    }

    pub(crate) fn refusing<'a>(
        repos: impl IntoIterator<Item = &'a str>,
        reason: &'static str,
    ) -> Self {
        Self::refusing_each(repos.into_iter().map(|repo| (repo, Some(reason))))
    }

    /// Refuses every repository, with its own reason where it has one.
    pub(crate) fn refusing_each<'a>(
        repos: impl IntoIterator<Item = (&'a str, Option<&'static str>)>,
    ) -> Self {
        Self {
            started: Vec::new(),
            refused: repos
                .into_iter()
                .map(|(repo, reason)| Refused {
                    repo: repo.into(),
                    reason: reason.unwrap_or("another repository was refused"),
                })
                .collect(),
        }
    }

    pub(crate) fn line(&self) -> String {
        format!(
            "{}\n",
            serde_json::to_string(self).expect("a reply of strings serializes")
        )
    }
}

/// One child session in a status reply; the package data is `None` when its
/// `status.md` is missing or unusable, `prompt` says whether it waits on a host prompt and
/// `dialog` whether it may sit at a dialog of its own, which is a guess. `busy` replaces that
/// guess while its `agents` file lists running work, with the seconds since the file changed.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Row {
    pub(crate) slug: String,
    pub(crate) session: &'static str,
    pub(crate) prompt: bool,
    pub(crate) dialog: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) busy: Option<u64>,
    /// Whether the user looks at an agent's transcript or at the agents screen there.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) view: bool,
    pub(crate) package: Option<String>,
    pub(crate) state: Option<&'static str>,
    pub(crate) done: Option<usize>,
    pub(crate) total: Option<usize>,
    pub(crate) age: Option<u64>,
    /// Every package of the `status.md` with its state, drawn in the panel only.
    #[serde(skip)]
    pub(crate) packages: Vec<(String, &'static str)>,
}

pub(crate) fn status_line(rows: Vec<Row>, name: Option<String>) -> String {
    #[derive(Serialize)]
    struct Status {
        status: Vec<Row>,
        name: Option<String>,
    }

    format!(
        "{}\n",
        serde_json::to_string(&Status { status: rows, name })
            .expect("a status of strings serializes")
    )
}

pub(crate) fn parse(line: &[u8]) -> Result<Request, &'static str> {
    // A derived struct would also accept its fields as a JSON array.
    if !line.trim_ascii_start().starts_with(b"{")
        || !printable(line.strip_suffix(b"\n").unwrap_or(line))
    {
        return Err("malformed request");
    }

    match serde_json::from_slice(line).map_err(|_| "malformed request")? {
        // JSON escapes can still smuggle control characters past the line check.
        Request::Launch(entries)
            if !entries.iter().all(|e| {
                printable(e.brief.as_bytes()) && printable_session(&e.repo, e.line.as_deref())
            }) =>
        {
            Err("malformed request")
        }
        Request::Grant(request)
            if !request
                .launches
                .iter()
                .all(|e| printable_session(&e.repo, e.line.as_deref())) =>
        {
            Err("malformed request")
        }
        Request::Launch(entries) if entries.is_empty() => Err("empty request"),
        Request::Status(body) | Request::Revoke(body) if !body.is_empty() => {
            Err("malformed request")
        }
        Request::Nudge(session) if !task::is_session(session.as_bytes()) => {
            Err("malformed request")
        }
        request => Ok(request),
    }
}

fn printable_session(repo: &str, line: Option<&str>) -> bool {
    printable(repo.as_bytes()) && line.is_none_or(|line| printable(line.as_bytes()))
}

/// Whether `name` matches `[A-Za-z0-9][A-Za-z0-9<punct>]{0,31}`.
pub(crate) fn is_name(name: &[u8], punct: &[u8]) -> bool {
    match name {
        [head, tail @ ..] => {
            name.len() <= 32
                && head.is_ascii_alphanumeric()
                && tail
                    .iter()
                    .all(|b| b.is_ascii_alphanumeric() || punct.contains(b))
        }
        [] => false,
    }
}

fn lower_or_digit(b: u8) -> bool {
    b.is_ascii_lowercase() || b.is_ascii_digit()
}

/// Fails with a message naming the task when `name` is not a valid task name.
pub(crate) fn check_task(name: &str) -> Result<(), String> {
    if task::is_name(name.as_bytes()) {
        Ok(())
    } else {
        Err(format!("invalid task name {}", json_string(name)))
    }
}

/// `[a-z0-9-]+\.md`
pub(crate) fn brief_name(text: &str) -> bool {
    text.strip_suffix(".md").is_some_and(|stem| {
        !stem.is_empty() && stem.bytes().all(|b| lower_or_digit(b) || b == b'-')
    })
}

/// An absolute path matching `[A-Za-z0-9._/-]+`.
pub(crate) fn repo_path(text: &str) -> bool {
    text.starts_with('/')
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._/-".contains(&b))
}

/// `name` with every `.` replaced by `_`, as a slug has it.
pub(crate) fn slug_form(name: &str) -> String {
    name.replace('.', "_")
}

/// The [`slug_form`] of the repository's basename, if that matches
/// `[A-Za-z0-9_][A-Za-z0-9_-]{0,63}`.
pub(crate) fn slug(repo: &str) -> Option<String> {
    let slug = slug_form(Path::new(repo).file_name()?.to_str()?);

    task::is_slug(slug.as_bytes()).then_some(slug)
}

/// A repository's slug or path, with `+<line>` for a line session.
pub(crate) fn with_line(repo: &str, line: Option<&str>) -> String {
    match line {
        Some(line) => format!("{repo}+{line}"),
        None => repo.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(repo: &str, brief: &str) -> Entry {
        Entry {
            repo: repo.into(),
            brief: brief.into(),
            line: None,
            preset: None,
        }
    }

    #[test]
    fn parse_accepts_a_launch_list() {
        assert_eq!(
            parse(br#" {"launch":[{"repo":"/a","brief":"b.md"},{"brief":"c.md","repo":"/d"}]}"#),
            Ok(Request::Launch(vec![
                entry("/a", "b.md"),
                entry("/d", "c.md")
            ]))
        );
    }

    #[test]
    fn parse_accepts_an_entry_with_a_line() {
        assert_eq!(
            parse(br#"{"launch":[{"repo":"/a","brief":"b.md","line":"api"},{"repo":"/a","brief":"b.md"}]}"#),
            Ok(Request::Launch(vec![
                Entry {
                    line: Some("api".into()),
                    ..entry("/a", "b.md")
                },
                entry("/a", "b.md")
            ]))
        );
    }

    #[test]
    fn parse_accepts_an_entry_with_a_preset() {
        assert_eq!(
            parse(br#"{"launch":[{"repo":"/a","brief":"b.md","preset":"hetzner"}]}"#),
            Ok(Request::Launch(vec![Entry {
                preset: Some("hetzner".into()),
                ..entry("/a", "b.md")
            }]))
        );
    }

    #[test]
    fn parse_accepts_a_grant_with_or_without_line_and_preset() {
        assert_eq!(
            parse(br#"{"grant":{"mode":"away","minutes":90,"launches":[{"repo":"/a","count":2},{"repo":"/b","line":"api","preset":"hetzner","count":1}]}}"#),
            Ok(Request::Grant(GrantRequest {
                mode: Mode::Away,
                minutes: 90,
                launches: vec![
                    GrantEntry {
                        repo: "/a".into(),
                        line: None,
                        preset: None,
                        count: 2,
                    },
                    GrantEntry {
                        repo: "/b".into(),
                        line: Some("api".into()),
                        preset: Some("hetzner".into()),
                        count: 1,
                    },
                ],
            }))
        );
        assert!(matches!(
            parse(br#"{"grant":{"mode":"attended","minutes":1,"launches":[]}}"#),
            Ok(Request::Grant(GrantRequest {
                mode: Mode::Attended,
                ..
            }))
        ));
        assert!(matches!(
            parse(b"{\"revoke\":{}}\n"),
            Ok(Request::Revoke(body)) if body.is_empty()
        ));
    }

    #[test]
    fn parse_refuses_a_grant_or_revoke_of_another_form() {
        for line in [
            &br#"{"grant":{"minutes":1,"launches":[]}}"#[..],
            br#"{"grant":{"mode":"Away","minutes":1,"launches":[]}}"#,
            br#"{"grant":{"mode":"none","minutes":1,"launches":[]}}"#,
            br#"{"grant":{"mode":null,"minutes":1,"launches":[]}}"#,
            br#"{"grant":{"mode":"away","launches":[]}}"#,
            br#"{"grant":{"mode":"away","minutes":-1,"launches":[]}}"#,
            br#"{"grant":{"mode":"away","minutes":1}}"#,
            br#"{"grant":{"mode":"away","minutes":1,"launches":[],"reason":"x"}}"#,
            br#"{"grant":{"mode":"away","minutes":1,"launches":[{"repo":"/a"}]}}"#,
            br#"{"grant":{"mode":"away","minutes":1,"launches":[{"count":1}]}}"#,
            br#"{"grant":{"mode":"away","minutes":1,"launches":[{"repo":"/a","count":1,"brief":"b.md"}]}}"#,
            br#"{"grant":{"mode":"away","minutes":1,"launches":[{"repo":"/a\u0007","count":1}]}}"#,
            br#"{"grant":{"mode":"away","minutes":1,"launches":[{"repo":"/a","line":"a\n","count":1}]}}"#,
            br#"{"grant":{"mode":"away","minutes":1,"launches":[]},"revoke":{}}"#,
            br#"{"grant":{}}"#,
            br#"{"revoke":[]}"#,
            br#"{"revoke":null}"#,
            br#"{"revoke":{"x":1}}"#,
        ] {
            assert_eq!(
                parse(line),
                Err("malformed request"),
                "{}",
                String::from_utf8_lossy(line)
            );
        }
    }

    #[test]
    fn entries_are_named_by_repository_and_line() {
        assert_eq!(entry("/c/app", "b.md").name(), "/c/app");
        assert_eq!(
            Entry {
                line: Some("api".into()),
                ..entry("/c/app", "b.md")
            }
            .name(),
            "/c/app+api"
        );
    }

    #[test]
    fn parse_accepts_an_empty_status_request() {
        assert!(matches!(
            parse(b" { \"status\" : { } }\n"),
            Ok(Request::Status(body)) if body.is_empty()
        ));
    }

    #[test]
    fn parse_refuses_anything_but_one_launch_or_one_empty_status() {
        for line in [
            &br#"{"status":{},"launch":[{"repo":"/a","brief":"b.md"}]}"#[..],
            br#"{"launch":[{"repo":"/a","brief":"b.md"}],"status":{}}"#,
            br#"{"status":{},"status":{}}"#,
            br#"{"stat":{}}"#,
            br#"{}"#,
            br#"{"status":{"x":1}}"#,
            br#"{"status":[]}"#,
            br#"{"status":null}"#,
            br#"{"status":1}"#,
            br#""status""#,
            br#"{"status":{}"#,
        ] {
            assert!(
                matches!(parse(line), Err("malformed request")),
                "{}",
                String::from_utf8_lossy(line)
            );
        }
    }

    #[test]
    fn parse_accepts_one_name() {
        assert_eq!(
            parse(b" { \"name\" : \"alpha\" }\n"),
            Ok(Request::Name("alpha".into()))
        );
    }

    #[test]
    fn parse_refuses_a_name_beside_another_key_or_of_another_type() {
        for line in [
            &br#"{"name":"a","launch":[{"repo":"/a","brief":"b.md"}]}"#[..],
            br#"{"status":{},"name":"a"}"#,
            br#"{"name":"a","name":"b"}"#,
            br#"{"name":"a","x":1}"#,
            br#"{"names":"a"}"#,
            br#"{"Name":"a"}"#,
            br#"{"name":1}"#,
            br#"{"name":null}"#,
            br#"{"name":["a"]}"#,
            br#"{"name":{"name":"a"}}"#,
            br#""name""#,
        ] {
            assert_eq!(
                parse(line),
                Err("malformed request"),
                "{}",
                String::from_utf8_lossy(line)
            );
        }
    }

    #[test]
    fn parse_accepts_a_nudge_for_a_main_or_a_line_session() {
        assert_eq!(
            parse(b" { \"nudge\" : \"app\" }\n"),
            Ok(Request::Nudge("app".into()))
        );
        assert_eq!(
            parse(br#"{"nudge":"app+api"}"#),
            Ok(Request::Nudge("app+api".into()))
        );
    }

    #[test]
    fn parse_refuses_a_nudge_for_a_bad_session_beside_another_key_or_of_another_type() {
        for line in [
            &br#"{"nudge":""}"#[..],
            br#"{"nudge":"-app"}"#,
            br#"{"nudge":"app+API"}"#,
            br#"{"nudge":"app+"}"#,
            br#"{"nudge":"a/b"}"#,
            br#"{"nudge":"app\n"}"#,
            br#"{"nudge":"app\u001b"}"#,
            br#"{"nudge":"continue please"}"#,
            br#"{"nudge":1}"#,
            br#"{"nudge":null}"#,
            br#"{"nudge":["app"]}"#,
            br#"{"nudge":{"session":"app"}}"#,
            br#"{"nudge":"app","text":"go"}"#,
            br#"{"nudge":"app","nudge":"lib"}"#,
            br#"{"status":{},"nudge":"app"}"#,
            br#"{"Nudge":"app"}"#,
        ] {
            assert_eq!(
                parse(line),
                Err("malformed request"),
                "{}",
                String::from_utf8_lossy(line)
            );
        }
    }

    #[test]
    fn status_reply_is_one_json_line() {
        let row = Row {
            slug: "a".into(),
            session: "running",
            prompt: true,
            dialog: false,
            busy: None,
            view: false,
            package: Some("strip".into()),
            state: Some("working"),
            done: Some(3),
            total: Some(11),
            age: Some(12),
            packages: vec![("strip".into(), "working"), ("CN-1".into(), "done")],
        };

        assert_eq!(
            status_line(vec![row.clone()], None),
            "{\"status\":[{\"slug\":\"a\",\"session\":\"running\",\"prompt\":true,\
             \"dialog\":false,\"package\":\"strip\",\"state\":\"working\",\"done\":3,\"total\":11,\"age\":12}],\
             \"name\":null}\n"
        );

        let busy = Row {
            busy: Some(120),
            ..row
        };

        assert!(status_line(vec![busy], None).contains("\"dialog\":false,\"busy\":120,"));
        assert_eq!(
            status_line(Vec::new(), Some("alpha".into())),
            "{\"status\":[],\"name\":\"alpha\"}\n"
        );
    }

    #[test]
    fn parse_refuses_malformed_requests() {
        for line in [
            &br#"[{"launch":[]}]"#[..],
            br#"{"launch":[{"repo":"/a","brief":"b.md"}],"extra":1}"#,
            br#"{"launch":[{"repo":"/a","brief":"b.md","cwd":"/"}]}"#,
            br#"{"launch":[{"repo":"/a"}]}"#,
            br#"{"launch":{"repo":"/a","brief":"b.md"}}"#,
            br#"{"launch":[{"repo":"/a\u0007","brief":"b.md"}]}"#,
            br#"{"launch":[{"repo":"/a","brief":"b.md","line":"a\u001b"}]}"#,
            br#"{"launch":[{"repo":"/a","brief":"b.md","line":"a","lane":"b"}]}"#,
            br#"{"launch":[{"repo":"/a","brief":"b.md","line":1}]}"#,
            br#"{"launch":[{"repo":"/a","brief":"b.md","preset":1}]}"#,
            "{\"launch\":[{\"repo\":\"/\u{e9}\",\"brief\":\"b.md\"}]}".as_bytes(),
            b"{\"launch\":[]}\t",
            b"not json",
        ] {
            assert_eq!(
                parse(line),
                Err("malformed request"),
                "{}",
                String::from_utf8_lossy(line)
            );
        }
        assert_eq!(parse(br#"{"launch":[]}"#), Err("empty request"));
    }

    #[test]
    fn reply_is_one_json_line() {
        assert_eq!(
            Reply::unattributed("busy").line(),
            "{\"started\":[],\"refused\":[{\"repo\":\"\",\"reason\":\"busy\"}]}\n"
        );
    }

    #[test]
    fn names_follow_their_patterns() {
        assert!(brief_name("brief-1.md") && brief_name("-.md"));
        assert!(!brief_name(".md") && !brief_name("Brief.md") && !brief_name("a/b.md"));
        assert!(!brief_name("a.md.md") && !brief_name("a.txt"));
        assert!(repo_path("/home/u/Code/a.b_c-d") && !repo_path("a/b"));
        assert!(!repo_path("/a b") && !repo_path("/a:b") && !repo_path("/a\n"));
    }

    #[test]
    fn slug_replaces_dots_and_checks_the_pattern() {
        assert_eq!(slug("/c/lib.rs").as_deref(), Some("lib_rs"));
        assert_eq!(slug("/c/.dot").as_deref(), Some("_dot"));
        assert_eq!(slug("/c/a-b_C").as_deref(), Some("a-b_C"));
        assert_eq!(
            slug(&format!("/c/{}", "a".repeat(64))).map(|s| s.len()),
            Some(64)
        );
        assert_eq!(slug(&format!("/c/{}", "a".repeat(65))), None);
        assert_eq!(slug("/c/-a"), None);
        assert_eq!(slug("/"), None);
        assert_eq!(slug("/c/.."), None);
    }
}
