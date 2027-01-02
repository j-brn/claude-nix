//! The question to the user on the host, which blocks a thread while the call waits.

use std::fmt;
use std::sync::Arc;
use std::time::Instant;

use host_prompt::Answer;
use tokio::task;

use crate::session::Filter;

const MAX_TEXT: usize = 16 << 10;

/// Why there is no yes.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Refusal {
    Length,
    Denied,
    PromptOpen,
    NoTerminal,
    Gone,
}

impl Refusal {
    /// What the journal calls it.
    pub(crate) fn event(self) -> &'static str {
        match self {
            Self::Length => "refused reason=length",
            Self::Denied => "denied",
            Self::PromptOpen => "refused reason=prompt-open",
            Self::NoTerminal => "no-terminal",
            Self::Gone => "gone",
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::Length => "refused, the text for the prompt is over 16 KiB",
            Self::Denied => "denied or not answered in time",
            Self::PromptOpen => "refused, another host prompt is open",
            Self::NoTerminal => {
                "undecided, no terminal could answer the prompt in time, or none could show it and \
                 no dialog could show it whole; it can be asked again once the user is back"
            }
            Self::Gone => "cancelled during the prompt",
        })
    }
}

impl Filter {
    /// Asks the user `text`, which takes their yes only when it was shown whole, and writes the
    /// answer to the journal after `subject`. Dropped, it closes a prompt on a terminal, and the
    /// answer of a dialog counts for nothing.
    pub(crate) async fn ask(
        &'static self,
        title: &str,
        text: String,
        subject: &str,
    ) -> Result<(), Refusal> {
        if text.len() > MAX_TEXT {
            self.note(Refusal::Length.event(), subject);
            return Err(Refusal::Length);
        }

        self.note("asked", subject);

        let title = format!("--title={title}");
        let subject = subject.to_owned();
        let call = Arc::new(());
        let caller = Arc::downgrade(&call);
        let asked = task::spawn_blocking(move || {
            let alive = || caller.strong_count() > 0;
            let answer = self.prompt.ask_whole(
                Instant::now() + self.prompt.timeout(),
                &[&title, "--width=760", "--no-wrap"],
                &text,
                &alive,
            );
            let decision = match answer {
                Answer::Allowed | Answer::Refused if !alive() => Err(Refusal::Gone),
                Answer::Allowed => Ok(()),
                Answer::Denied | Answer::Extra => Err(Refusal::Denied),
                Answer::Refused => Err(Refusal::PromptOpen),
                Answer::NoTerminal => Err(Refusal::NoTerminal),
            };

            self.note(
                decision.map_or_else(Refusal::event, |()| "allowed"),
                &subject,
            );

            decision
        });
        let decision = asked.await.expect("a prompt does not panic");

        // Held until here, since the prompt ends without it.
        drop(call);

        decision
    }
}
