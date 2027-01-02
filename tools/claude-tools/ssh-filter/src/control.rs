//! What a session asks about its pushes: to approve some in advance, and to revoke that.

use std::os::unix::net::UnixStream;
use std::sync::MutexGuard;
use std::time::Instant;

use host_prompt::Answer;

use crate::filter::{Decision, NO_WRAP};
use crate::grant::{Grants, Mode, Request};
use crate::relay::{Relay, left};

const DENIED: i32 = 1;
const MALFORMED: i32 = 2;
const UNDECIDED: i32 = 3;
const EXISTS: &str = "a grant exists, revoke it first";

impl Relay {
    /// Serves the request in `args` and returns the exit status of the client and what it says.
    pub(crate) fn control(&self, conn: &UnixStream, args: &[&str]) -> (i32, String) {
        let Some(grants) = self.filter.grants.as_ref().filter(|_| self.owner) else {
            self.filter.note("grant", "-", "-", Decision::Refused);

            return (
                MALFORMED,
                "this session cannot approve or revoke pushes".into(),
            );
        };

        if let ["revoke"] = args {
            return self.revoke(grants);
        }

        match Request::parse(
            args,
            &self.filter.hosts,
            grants.is_of_jail(&self.filter.unit),
        ) {
            Some(request) => self.grant(conn, grants, request),
            None => {
                self.filter.note("grant", "-", "-", Decision::Refused);

                (
                    MALFORMED,
                    "expected attended|away <minutes> (<host> <path> <branch> <pushes>|new)... or \
                     revoke, with 1 to 1440 minutes, known hosts, at most 8 entries, 1 to 9 pushes \
                     each, and new only outside a task"
                        .into(),
                )
            }
        }
    }

    fn revokes(&self) -> MutexGuard<'_, u64> {
        self.revokes.lock().expect("no thread panics holding it")
    }

    /// Cancels every request that is still at its prompt. None writes a grant while the guard is
    /// held.
    pub(crate) fn cancel(&self) -> MutexGuard<'_, u64> {
        let mut revokes = self.revokes();

        *revokes += 1;

        revokes
    }

    // Cancels also when it fails, so that a request still at its prompt ends in any case.
    fn revoke(&self, grants: &Grants) -> (i32, String) {
        let _revokes = self.cancel();

        match grants.remove() {
            Ok(()) => {
                self.filter.note("revoke", "-", "-", Decision::Allowed);

                (0, String::new())
            }
            Err(e) => {
                self.filter.note("revoke", "-", "-", Decision::Refused);

                (DENIED, format!("cannot revoke: {e}"))
            }
        }
    }

    fn grant(&self, conn: &UnixStream, grants: &Grants, request: Request) -> (i32, String) {
        let before = *self.revokes();
        let detail = request.to_string();

        // No question may come up while the user is away.
        if self.filter.is_away() {
            self.filter.note("grant", &detail, "-", Decision::Refused);

            return (DENIED, EXISTS.into());
        }

        let answer = if request.is_empty() {
            Answer::Allowed
        } else {
            self.ask(conn, grants, &request, before)
        };
        let revokes = self.revokes();
        let (decision, status, said) = if *revokes != before {
            (Decision::Refused, DENIED, "revoked meanwhile".into())
        } else {
            match answer {
                Answer::Allowed => write(conn, grants, request),
                Answer::Denied | Answer::Extra => (Decision::Denied, DENIED, "denied".into()),
                Answer::Refused => (
                    Decision::Refused,
                    UNDECIDED,
                    "undecided, another question is open".into(),
                ),
                Answer::NoTerminal => (
                    Decision::NoTerminal,
                    UNDECIDED,
                    "undecided, no terminal could show the question".into(),
                ),
            }
        };

        self.filter.note("grant", &detail, "-", decision);

        (status, said)
    }

    // In tmux the question goes when the client leaves or the session has revoked since `before`. A
    // dialog stays until it is answered or times out, and its answer then counts for nothing.
    fn ask(&self, conn: &UnixStream, grants: &Grants, request: &Request, before: u64) -> Answer {
        let prompt = &self.filter.prompt;
        let text = grants.question(request, &self.filter.unit, &self.filter.git_root);

        prompt.ask_whole(
            Instant::now() + prompt.timeout(),
            &[NO_WRAP],
            &text,
            &|| !left(conn) && *self.revokes() == before,
        )
    }
}

// Under the lock of the revokes, so no other request can grant for a user who is away in between.
fn write(conn: &UnixStream, grants: &Grants, request: Request) -> (Decision, i32, String) {
    if grants.mode() == Some(Mode::Away) {
        return (Decision::Refused, DENIED, EXISTS.into());
    }

    if left(conn) {
        return (Decision::Refused, UNDECIDED, "the client left".into());
    }

    let decision = if request.is_empty() {
        Decision::Empty
    } else {
        Decision::Allowed
    };

    match grants.write(request) {
        Ok(()) => (decision, 0, String::new()),
        Err(e) => (
            Decision::Refused,
            DENIED,
            format!("cannot write the grant: {e}"),
        ),
    }
}
