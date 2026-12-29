//! The question and answer frames between a host helper and its prompt program.

use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};
use std::{mem, str};

pub(super) const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
pub(super) const QUESTION_LIMIT: usize = 64 * 1024;
pub(super) const CONTEXT_LIMIT: usize = 64 * 1024;

/// The kind of a question whose first choice leads to the password field.
pub(crate) const UNLOCK: &str = "unlock";

/// The reply of a prompt program whose question ran out of time.
pub(super) const EXPIRED: &str = "expired";
/// The reply to a question the user turned down.
pub(crate) const DENY: &str = "deny";
/// The reply of a prompt program whose unlock program succeeded.
pub(crate) const UNLOCKED: &str = "unlocked";
/// The reply of a prompt program that ends while its unlock program still runs.
pub(crate) const STARTED: &str = "started";

pub(super) enum Heard {
    Reply(String),
    Nothing,
    Closed,
}

/// The helper's end of the stream to the prompt program, with what it has read of the reply.
pub(super) struct Exchange {
    pub(super) stream: UnixStream,
    line: Vec<u8>,
    limit: usize,
}

impl Exchange {
    pub(super) fn new(stream: UnixStream, limit: usize) -> Self {
        Self {
            stream,
            line: Vec::new(),
            limit,
        }
    }

    pub(super) fn send(&mut self, question: &[u8], deadline: Instant) -> Option<()> {
        self.stream
            .set_write_timeout(Some(remaining(deadline)?))
            .ok()?;
        self.stream.write_all(question).ok()
    }

    /// Reads until the reply is whole, the program closes its end or `until` passes. A reply that
    /// is too long or no UTF-8 reads as an empty one.
    pub(super) fn hear(&mut self, until: Instant) -> Heard {
        let mut chunk = [0; 64];

        loop {
            let Some(left) = remaining(until) else {
                return Heard::Nothing;
            };

            if self.stream.set_read_timeout(Some(left)).is_err() {
                return Heard::Closed;
            }

            match self.stream.read(&mut chunk) {
                Ok(0) => return Heard::Closed,
                Ok(n) => self.line.extend_from_slice(&chunk[..n]),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {
                    continue;
                }
                Err(_) => return Heard::Closed,
            }

            if let Some(end) = self.line.iter().position(|&b| b == b'\n') {
                self.line.truncate(end);

                return Heard::Reply(
                    String::from_utf8(mem::take(&mut self.line)).unwrap_or_default(),
                );
            }

            if self.line.len() > self.limit {
                return Heard::Reply(String::new());
            }
        }
    }
}

pub(super) fn encode(
    kind: &str,
    timeout: u32,
    options: &[&str],
    text: &str,
    context: &str,
    cells: &[&str],
) -> Option<Vec<u8>> {
    let timeout = timeout.to_string();
    let fields: Vec<&str> = [
        kind,
        &timeout,
        option(options, "--title="),
        option(options, "--extra-button="),
        text,
        context,
    ]
    .into_iter()
    .chain(cells.iter().copied())
    .collect();

    if fields.iter().any(|field| field.contains('\0')) {
        return None;
    }

    let payload = fields.join("\0");

    // The context and the separator before it count against neither limit.
    if payload.len() - context.len() - 1 > QUESTION_LIMIT || context.len() > CONTEXT_LIMIT {
        return None;
    }

    let mut frame = u32::try_from(payload.len()).ok()?.to_be_bytes().to_vec();

    frame.extend_from_slice(payload.as_bytes());

    Some(frame)
}

/// What a question about the locked vault has beside its text.
#[derive(Clone)]
pub(super) struct Unlock<'a> {
    pub(super) program: &'a str,
    pub(super) phrase: &'a str,
    // The status with which the unlock program failed before the question came back.
    pub(super) failed: Option<i32>,
}

#[derive(Clone)]
pub(super) struct Question<'a> {
    pub(super) pick: bool,
    pub(super) timeout: u32,
    pub(super) title: &'a str,
    pub(super) label: &'a str,
    pub(super) text: &'a str,
    pub(super) context: &'a str,
    pub(super) rows: Vec<[&'a str; 3]>,
    pub(super) unlock: Option<Unlock<'a>>,
}

pub(super) fn read_frame(stream: &mut UnixStream) -> Option<Vec<u8>> {
    stream.set_read_timeout(Some(CONNECT_TIMEOUT)).ok()?;

    let mut len = [0; 4];

    stream.read_exact(&mut len).ok()?;

    let len = usize::try_from(u32::from_be_bytes(len)).ok()?;

    if len > QUESTION_LIMIT + 1 + CONTEXT_LIMIT {
        return None;
    }

    let mut payload = vec![0; len];

    stream.read_exact(&mut payload).ok()?;

    Some(payload)
}

pub(super) fn parse(payload: &str) -> Option<Question<'_>> {
    let fields: Vec<&str> = payload.split('\0').collect();
    let [kind, timeout, title, label, text, context, cells @ ..] = fields.as_slice() else {
        return None;
    };
    let (pick, unlock) = match (*kind, cells) {
        ("ask", []) => (false, None),
        ("pick", _) if cells.len() % 3 == 0 => (true, None),
        (UNLOCK, [program, phrase]) => (
            false,
            Some(Unlock {
                program,
                phrase,
                failed: None,
            }),
        ),
        _ => return None,
    };

    if !digits(timeout) {
        return None;
    }

    Some(Question {
        pick,
        timeout: timeout.parse().ok()?,
        title,
        label,
        text,
        context,
        rows: if pick {
            cells.as_chunks::<3>().0.to_vec()
        } else {
            Vec::new()
        },
        unlock,
    })
}

pub(super) fn digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

pub(crate) fn option<'a>(options: &[&'a str], prefix: &str) -> &'a str {
    options
        .iter()
        .find_map(|option| option.strip_prefix(prefix))
        .unwrap_or("")
}

pub(super) fn remaining(deadline: Instant) -> Option<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|left| !left.is_zero())
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::*;

    fn read(frame: &[u8]) -> Option<Vec<u8>> {
        let (mut ours, theirs) = UnixStream::pair().unwrap();

        // Dropped before the writer is joined, so a refused frame cannot leave it blocked.
        thread::scope(|s| {
            s.spawn(move || (&theirs).write_all(frame));

            let payload = read_frame(&mut ours);

            drop(ours);
            payload
        })
    }

    #[test]
    fn encode_and_read_frame_share_one_bound() {
        let text = "x".repeat(QUESTION_LIMIT - "ask\x005\0\0\0".len());
        let context = "c".repeat(CONTEXT_LIMIT);
        let longest = encode("ask", 5, &[], &text, &context, &[]).unwrap();
        let mut over = u32::try_from(longest.len() - 3)
            .unwrap()
            .to_be_bytes()
            .to_vec();

        over.extend_from_slice(&longest[4..]);
        over.push(b'c');

        assert_eq!(longest.len() - 4, QUESTION_LIMIT + 1 + CONTEXT_LIMIT);
        assert_eq!(read(&longest).unwrap(), longest[4..]);
        assert!(read(&over).is_none());
        assert!(encode("ask", 5, &[], &(text.clone() + "x"), &context, &[]).is_none());
        assert!(encode("ask", 5, &[], &text, &(context.clone() + "c"), &[]).is_none());
        assert!(encode("ask", 5, &["--title=T"], &text, "", &[]).is_none());
    }

    #[test]
    fn an_unlock_question_carries_the_program_and_the_phrase() {
        let cells = ["/bin/unlock", "blue heron"];
        let frame = encode(UNLOCK, 7, &["--title=T"], "text", "ctx", &cells).unwrap();
        let question = parse(str::from_utf8(&frame[4..]).unwrap()).unwrap();
        let unlock = question.unlock.unwrap();

        assert!(!question.pick && question.rows.is_empty());
        assert_eq!((question.text, question.context), ("text", "ctx"));
        assert_eq!([unlock.program, unlock.phrase], cells);
        assert_eq!(unlock.failed, None);
    }

    #[test]
    fn question_round_trips_and_rejects_malformed_frames() {
        let frame = encode(
            "pick",
            7,
            &["--title=T"],
            "a\nb",
            "s\nt",
            &["/r/a", "", "x"],
        )
        .unwrap();
        let payload = str::from_utf8(&frame[4..]).unwrap();
        let question = parse(payload).unwrap();

        assert_eq!(
            frame[..4],
            u32::try_from(payload.len()).unwrap().to_be_bytes()
        );
        assert!(question.pick);
        assert_eq!(question.timeout, 7);
        assert_eq!((question.title, question.label), ("T", ""));
        assert_eq!((question.text, question.context), ("a\nb", "s\nt"));
        assert_eq!(question.rows, [["/r/a", "", "x"]]);

        assert!(encode("ask", 5, &[], "a\0b", "", &[]).is_none());
        assert!(encode("ask", 5, &[], "a", "b\0", &[]).is_none());
        assert!(encode("ask", 5, &[], &"x".repeat(QUESTION_LIMIT), "", &[]).is_none());

        for bad in [
            "ask\x005\0T\0\0text",
            "pick\x005\0T\0\0text\0/r/a\0\0x",
            "ask\x005\0T\0\0text\0ctx\0extra",
            "ask\x005\0T\0",
            "pick\x005\0T\0\0text\0ctx\0a\0b",
            "other\x005\0T\0\0text\0ctx",
            "ask\0soon\0T\0\0text\0ctx",
            "unlock\x005\0T\0\0text\0ctx",
            "unlock\x005\0T\0\0text\0ctx\0/bin/unlock",
            "unlock\x005\0T\0\0text\0ctx\0/bin/unlock\0heron\0x",
        ] {
            assert!(parse(bad).is_none(), "{bad:?}");
        }
    }
}
