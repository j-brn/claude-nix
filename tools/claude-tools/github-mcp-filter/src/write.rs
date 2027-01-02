//! The way of a write from the session's call to GitHub: the facts, the user's approval and the one
//! request.

use std::sync::Arc;

use host_prompt::{WRAP, name_jail};
use host_service::wrap_words;

use crate::actions::{Action, Tip};
use crate::github::{Write, WriteError};
use crate::grant::Claim;
use crate::prompt::Refusal;
use crate::session::{Filter, quoted};

const TITLE: &str = "Claude GitHub request";
// In seconds, for the connection and for the answer.
pub(crate) const LIMIT: u32 = 60;

impl Filter {
    /// Does `action` on GitHub if the user approves it or has approved it ahead, and returns what
    /// came of it.
    pub(crate) async fn write(&'static self, action: Action) -> Result<String, String> {
        if self.prompt.is_open() && !self.lock_grants().may_allow(&action) {
            self.note(Refusal::PromptOpen.event(), &action.to_string());
            return Err(Refusal::PromptOpen.to_string());
        }

        let ready = action.prepare(&self.github).await.inspect_err(|e| {
            self.note("refused", &format!("reason={} {action}", quoted(e)));
        })?;
        let subject = format!("{action} {}", ready.facts);
        let claim = self.lock_grants().claim(&action, ready.tip.as_ref());
        let grant = match claim {
            Claim::Granted { change, left } => {
                self.note("granted", &format!("left={left} {subject}"));
                Some(change)
            }
            Claim::Refused => {
                self.note("refused reason=not-granted", &subject);
                return Err(
                    "not in the away grant, or what it is about has changed since; /back ends it"
                        .into(),
                );
            }
            Claim::Ask => {
                let sentence = format!(
                    "{} asks to {} on GitHub:",
                    name_jail(&self.unit, self.meta.as_deref()),
                    action.purpose()
                );
                let text = format!("{}\n\n{}", wrap_words(&sentence, WRAP), ready.text);

                self.ask(TITLE, text, &subject)
                    .await
                    .map_err(|refusal| refusal.to_string())?;

                if let Some(shown) = &ready.tip {
                    self.check_unchanged(&action, shown)
                        .await
                        .inspect_err(|e| {
                            self.note("not-sent", &format!("{subject}: {}", quoted(e)));
                        })?;
                }

                None
            }
        };

        self.send(action, ready.write, subject, grant)
            .await
            .map_err(|e| e.to_string())
    }

    /// Refuses a merge that is no longer what the user was `shown`.
    async fn check_unchanged(&self, action: &Action, shown: &Tip) -> Result<(), String> {
        let now = action
            .prepare(&self.github)
            .await
            .map_err(|e| format!("not sent after the yes: {e}"))?;

        match now.tip {
            Some(tip) if tip == *shown => Ok(()),
            _ => Err(format!(
                "not sent, since the pull request changed after the prompt: it showed {shown}, now \
                 it has {}",
                now.facts
            )),
        }
    }

    /// Sends `write` once, and not when it rests on a `grant` that has ended.
    async fn send(
        &'static self,
        action: Action,
        write: Write,
        subject: String,
        grant: Option<u64>,
    ) -> Result<String, WriteError> {
        let call = Arc::new(());
        let caller = Arc::downgrade(&call);
        // A task of its own, since a cancelled call must not cut the request off.
        let sent = tokio::spawn(async move {
            let _sending = self.sending.read().await;
            let check = || {
                if caller.strong_count() == 0 {
                    return Err("the call was cancelled");
                }

                if grant.is_some_and(|change| !self.lock_grants().is_current(change)) {
                    return Err("the approval ahead was revoked");
                }

                Ok(())
            };
            let outcome = self
                .github
                .write(write, self.second * LIMIT, check)
                .await
                .and_then(|answer| action.report(&answer));
            let (event, text) = match &outcome {
                Ok(report) => ("sent", report.clone()),
                Err(e @ WriteError::NotSent(_)) => ("not-sent", e.to_string()),
                Err(e @ (WriteError::Refused(_) | WriteError::Unknown(_))) => {
                    ("sent", e.to_string())
                }
            };

            self.note(event, &format!("{subject}: {}", quoted(&text)));

            outcome
        });

        let outcome = sent.await.expect("sending does not panic");

        // Held until here: without it, a request that is not written yet is not sent.
        drop(call);

        outcome
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::sync::Mutex;
    use std::time::Duration;

    use host_prompt::Prompt;
    use hyper::Method;
    use serde_json::json;
    use test_support::{short_socket_dir, unique};
    use tokio::io::AsyncReadExt;
    use tokio::net::UnixListener;
    use tokio::sync::RwLock;
    use tokio::time;

    use super::*;
    use crate::github::GitHub;
    use crate::server::Server;

    #[tokio::test]
    async fn a_write_whose_call_or_approval_ends_before_the_request_is_not_sent() {
        let dir = short_socket_dir(Path::new(&unique("github-mcp-write")));
        let proxy = UnixListener::bind(dir.join("proxy")).unwrap();
        let filter: &'static Filter = Box::leak(Box::new(Filter {
            unit: "test".into(),
            server: Server::new(dir.join("server")),
            github: GitHub::new(dir.join("proxy")),
            second: Duration::from_millis(100),
            prompt: Prompt::new(dir.join("zenity"), 1),
            meta: None,
            child: false,
            grants: Mutex::default(),
            sending: RwLock::default(),
        }));
        let send = |grant| {
            let write = Write {
                method: Method::PUT,
                path: "/merge".into(),
                body: String::new(),
            };

            filter.send(
                Action::from_entry("merge o/r#5 squash").unwrap(),
                write,
                "merge".into(),
                grant,
            )
        };
        let received = async || {
            let (mut conn, _) = proxy.accept().await.unwrap();
            let mut request = String::new();

            conn.read_to_string(&mut request).await.unwrap();

            request
        };

        // Either write waits for this lock between the claim and the request.
        let held = filter.sending.write().await;

        // Started, and dropped as a cancelled call is.
        assert!(time::timeout(Duration::ZERO, send(None)).await.is_err());
        drop(held);
        assert_eq!(received().await, "");

        let held = filter.sending.write().await;
        let revoke = async {
            filter.answer_grant(json!({"grant": "revoke"})).await;
            drop(held);
        };
        let (outcome, ()) = tokio::join!(send(Some(0)), revoke);

        assert_eq!(
            outcome.unwrap_err().to_string(),
            "not sent: the approval ahead was revoked"
        );
        assert_eq!(received().await, "");
        fs::remove_dir_all(dir).unwrap();
    }
}
