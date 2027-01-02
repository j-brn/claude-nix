//! Writes that the user approves ahead.

use std::mem;
use std::sync::MutexGuard;
use std::time::Duration;

use host_prompt::{WRAP, name_jail};
use host_service::{GRANT_MINUTES, GrantMode, boottime, wrap_words};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::actions::{Action, Tip};
use crate::prompt::Refusal;
use crate::protocol::{Line, is_small, strict};
use crate::session::{Filter, quoted};

const TITLE: &str = "Claude approval ahead";
const MAX_ENTRIES: usize = 8;

/// The approvals of a session, if it has any.
#[derive(Default)]
pub(crate) struct Grants {
    // From the user's yes until the revoke, also past its deadline.
    current: Option<Grant>,
    // Counts grants and revokes, so that what began before one notices it.
    changes: u64,
}

struct Grant {
    mode: GrantMode,
    // As `boottime` counts.
    until: Duration,
    /// Those not used yet.
    entries: Vec<Entry>,
}

struct Entry {
    action: Action,
    tip: Option<Tip>,
}

/// What the approvals ahead say about a write.
#[derive(Debug, PartialEq)]
pub(crate) enum Claim {
    /// It may be sent while `change` is the latest one.
    Granted {
        change: u64,
        left: usize,
    },
    Refused,
    Ask,
}

impl Grants {
    /// Whether an entry allows `action` if the facts are as they were.
    pub(crate) fn may_allow(&self, action: &Action) -> bool {
        self.current.as_ref().is_some_and(|grant| {
            boottime() < grant.until && grant.entries.iter().any(|entry| entry.action == *action)
        })
    }

    /// Uses up the entry that allows `action` with the facts of `tip`.
    pub(crate) fn claim(&mut self, action: &Action, tip: Option<&Tip>) -> Claim {
        let Some(grant) = &mut self.current else {
            return Claim::Ask;
        };
        let entry = grant
            .entries
            .iter()
            .position(|entry| entry.action == *action && entry.tip.as_ref() == tip)
            .filter(|_| boottime() < grant.until);

        match (entry, grant.mode) {
            (Some(index), _) => {
                grant.entries.swap_remove(index);

                Claim::Granted {
                    change: self.changes,
                    left: grant.entries.len(),
                }
            }
            (None, GrantMode::Away) => Claim::Refused,
            (None, GrantMode::Attended) => Claim::Ask,
        }
    }

    /// Whether no grant and no revoke came after `change`.
    pub(crate) fn is_current(&self, change: u64) -> bool {
        self.changes == change
    }

    fn is_away(&self) -> bool {
        self.current
            .as_ref()
            .is_some_and(|grant| grant.mode == GrantMode::Away)
    }

    fn replace(&mut self, grant: Option<Grant>) -> Option<Grant> {
        self.changes += 1;

        mem::replace(&mut self.current, grant)
    }
}

/// What `claude-github grant` and `claude-github revoke` send.
#[derive(Deserialize)]
#[serde(tag = "grant", rename_all = "lowercase", deny_unknown_fields)]
enum Request {
    Request {
        mode: GrantMode,
        minutes: u32,
        entries: Vec<String>,
    },
    // With braces, since serde ignores unknown fields beside a tag without content.
    Revoke {},
}

/// The request about approvals in the first `line` of a connection, which is no message of MCP then.
pub(crate) fn request(line: &Line) -> Option<Value> {
    match line {
        Line::Whole(line) if is_small(line) => {
            strict(line).ok().filter(|r| r.get("grant").is_some())
        }
        Line::Whole(_) | Line::TooLong => None,
    }
}

impl Filter {
    pub(crate) fn lock_grants(&self) -> MutexGuard<'_, Grants> {
        self.grants
            .lock()
            .expect("nothing panics holding the grants")
    }

    /// Answers what [`request`] found.
    pub(crate) async fn answer_grant(&'static self, request: Value) -> Value {
        match self.change_grant(request).await {
            Ok(text) => json!({"ok": text}),
            Err(reason) => {
                self.note("refused", &format!("grant: {}", quoted(&reason)));

                json!({"error": reason})
            }
        }
    }

    async fn change_grant(&'static self, request: Value) -> Result<String, String> {
        if self.child {
            return Err("a child session cannot have GitHub requests approved ahead".into());
        }

        match serde_json::from_value(request).map_err(|e| format!("malformed request: {e}"))? {
            Request::Request {
                mode,
                minutes,
                entries,
            } => self.grant(mode, minutes, entries).await,
            Request::Revoke {} => {
                let mut grants = self.lock_grants();
                let left = grants.replace(None).map_or(0, |grant| grant.entries.len());

                self.note("revoked", &format!("left={left}"));

                Ok("revoked".into())
            }
        }
    }

    async fn grant(
        &'static self,
        mode: GrantMode,
        minutes: u32,
        entries: Vec<String>,
    ) -> Result<String, String> {
        let actions = parse(mode, minutes, &entries)?;
        let change = {
            let grants = self.lock_grants();

            if grants.is_away() {
                return Err("there is an away grant already; revoke it first".into());
            }

            grants.changes
        };

        // Without entries there is nothing to ask.
        if !actions.is_empty() && self.prompt.is_open() {
            return Err(Refusal::PromptOpen.to_string());
        }

        let (mut blocks, entries, facts) = self.read_entries(actions).await?;
        let subject = format!(
            "grant mode={mode} minutes={minutes} entries={}{facts}",
            entries.len()
        );

        if entries.is_empty() {
            self.note("unasked", &subject);
        } else {
            let sentence = format!(
                "{} asks to send these requests to GitHub without asking again, for {} h {} min \
                 after you approve:",
                name_jail(&self.unit, self.meta.as_deref()),
                minutes / 60,
                minutes % 60
            );

            blocks.insert(0, wrap_words(&sentence, WRAP));
            // Last, since the terminal takes a yes only at the end of the text.
            blocks.push(mode.rest().into());
            self.ask(TITLE, blocks.join("\n\n"), &subject)
                .await
                .map_err(|refusal| refusal.to_string())?;
        }

        let mut grants = self.lock_grants();

        if !grants.is_current(change) {
            return Err("not granted, a revoke or another grant came first".into());
        }

        grants.replace(Some(Grant {
            mode,
            until: boottime() + Duration::from_secs(u64::from(minutes) * 60),
            entries,
        }));

        Ok(format!("granted for {minutes} minutes"))
    }

    /// Reads the facts of `actions`. Returns what the user is shown of each, the entries of the
    /// grant, and the facts for the journal.
    async fn read_entries(
        &self,
        actions: Vec<Action>,
    ) -> Result<(Vec<String>, Vec<Entry>, String), String> {
        let count = actions.len();
        let (mut blocks, mut entries, mut facts) = (Vec::new(), Vec::new(), String::new());

        for (i, action) in (1..).zip(actions) {
            let ready = action
                .prepare(&self.github)
                .await
                .map_err(|e| format!("entry {i}: {e}"))?;

            facts.push_str(&format!("; {action} {}", ready.facts));
            blocks.push(format!(
                "Request {i} of {count}, once: {}\n{}",
                action.purpose(),
                ready.text
            ));
            entries.push(Entry {
                action,
                tip: ready.tip,
            });
        }

        Ok((blocks, entries, facts))
    }
}

/// The writes that the `entries` name, if a grant can have them.
fn parse(mode: GrantMode, minutes: u32, entries: &[String]) -> Result<Vec<Action>, String> {
    if !GRANT_MINUTES.contains(&minutes) || entries.len() > MAX_ENTRIES {
        return Err(format!(
            "a grant takes {} to {} minutes and at most {MAX_ENTRIES} entries",
            GRANT_MINUTES.start(),
            GRANT_MINUTES.end()
        ));
    }

    if entries.is_empty() && mode == GrantMode::Attended {
        return Err("an attended grant needs an entry".into());
    }

    let mut actions = Vec::new();

    for (i, entry) in (1..).zip(entries) {
        let action = Action::from_entry(entry).map_err(|e| format!("entry {i}: {e}"))?;

        if action.is_merge() && actions.contains(&action) {
            return Err(format!("entry {i}: this merge is in the list already"));
        }

        actions.push(action);
    }

    Ok(actions)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn action() -> Action {
        Action::from_entry("run-workflow o/r ci.yml main").unwrap()
    }

    fn grants(mode: GrantMode, until: Duration) -> Grants {
        let entries = vec![Entry {
            action: action(),
            tip: None,
        }];

        Grants {
            current: Some(Grant {
                mode,
                until,
                entries,
            }),
            changes: 1,
        }
    }

    #[test]
    fn past_the_deadline_nothing_is_allowed_and_the_mode_still_holds() {
        for (mode, claim) in [
            (GrantMode::Attended, Claim::Ask),
            (GrantMode::Away, Claim::Refused),
        ] {
            let mut grants = grants(mode, boottime());

            assert!(!grants.may_allow(&action()));
            assert_eq!(grants.claim(&action(), None), claim);
        }
    }

    #[test]
    fn a_claimed_write_notices_a_revoke_before_it_is_sent() {
        let mut grants = grants(GrantMode::Away, Duration::MAX);

        assert!(grants.may_allow(&action()));

        let claim = grants.claim(&action(), None);

        assert_eq!(claim, Claim::Granted { change: 1, left: 0 });
        assert!(grants.is_current(1));
        grants.replace(None);
        assert!(!grants.is_current(1));
        assert_eq!(grants.claim(&action(), None), Claim::Ask);
    }
}
