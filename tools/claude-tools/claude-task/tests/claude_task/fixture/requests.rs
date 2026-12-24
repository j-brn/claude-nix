//! Requests to the launcher and the replies expected from it.

use serde_json::{Value, json};

pub(crate) fn no_status(slug: &str, session: &str) -> Value {
    json!({
        "slug": slug, "session": session, "prompt": false, "dialog": false, "package": null,
        "state": null,
        "done": null, "total": null, "age": null,
    })
}

/// A launch request whose entries may name a line.
pub(crate) fn launch_lines(entries: &[(&str, &str, Option<&str>)]) -> String {
    let entries: Vec<_> = entries
        .iter()
        .map(|(repo, brief, line)| match line {
            Some(line) => json!({ "repo": repo, "brief": brief, "line": line }),
            None => json!({ "repo": repo, "brief": brief }),
        })
        .collect();

    json!({ "launch": entries }).to_string()
}

pub(crate) fn launch(entries: &[(&str, &str)]) -> String {
    let entries: Vec<_> = entries
        .iter()
        .map(|(repo, brief)| serde_json::json!({ "repo": repo, "brief": brief }))
        .collect();

    serde_json::json!({ "launch": entries }).to_string()
}

pub(crate) fn line(entries: &[(&str, &str)]) -> Vec<u8> {
    format!("{}\n", launch(entries)).into_bytes()
}

pub(crate) fn json(text: &str) -> String {
    serde_json::to_string(text).unwrap()
}

pub(crate) fn reply(started: &[&str], refused: &[(&str, &str)]) -> String {
    let started: Vec<String> = started.iter().map(|repo| json(repo)).collect();
    let refused: Vec<String> = refused
        .iter()
        .map(|(repo, reason)| format!("{{\"repo\":{},\"reason\":{}}}", json(repo), json(reason)))
        .collect();

    format!(
        "{{\"started\":[{}],\"refused\":[{}]}}\n",
        started.join(","),
        refused.join(",")
    )
}

pub(crate) fn name_request(name: &str) -> String {
    json!({ "name": name }).to_string()
}

pub(crate) const NOT_CONFIRMED: &str = "claude-task: not confirmed; nothing was created\n";
