//! The session's transcript, found through its hint, and what its last answers offer to copy.
//! Every jail can write both files.

mod links;
mod markdown;

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::str;
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, bail, ensure};
use host_service::{boottime, is_uuid};
use jiff::Timestamp;
use nix::errno::Errno;
use nix::fcntl::{OFlag, OpenHow, ResolveFlag, openat2};
use nix::unistd::{SysconfVar, geteuid, sysconf};
use serde::Deserialize;

use crate::clean::Clean;

const MAX_HINT: u64 = 4096;
const TAIL: u64 = 4 * 1024 * 1024;
const MAX_ANSWERS: usize = 20;
const MAX_ENTRIES: usize = 50;
const MAX_TEXT: usize = 64 * 1024;
// The clock can be set forward after the hint was written, and the start of the process, which is
// counted back from now, then moves with it.
const CLOCK_STEP: Duration = Duration::from_secs(5 * 60);
const NO_ANSWER: &str = "the session has given no answer yet or must be restarted";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Code,
    Link,
}

/// A code block or link of an answer.
#[derive(Debug)]
pub(crate) struct Entry {
    pub(crate) kind: Kind,
    pub(crate) text: Clean,
    pub(crate) answered: Option<Timestamp>,
}

impl Entry {
    /// Whether the text is too large to copy.
    pub(crate) fn is_too_large(&self) -> bool {
        self.text.text().len() > MAX_TEXT
    }
}

/// The entries of the session whose claude-jail has the process id `pane`, those of the newest
/// answer first.
///
/// # Errors
///
/// Fails when the session has no transcript yet, or when its hint or its transcript is refused.
pub(crate) fn entries(home: &Path, pane: u32) -> Result<Vec<Entry>> {
    let below = File::open(home).context("the home directory cannot be opened")?;
    let hint = read_hint(&below, pane)?;
    let path = transcript_path(home, &hint)
        .context("the session's hint names no transcript of Claude Code, so it is refused")?;
    let tail = open_below(&below, path)
        .and_then(|file| Ok(read_tail(file)?))
        .context("the session's transcript cannot be read")?;

    Ok(parse(&tail))
}

fn read_hint(home: &File, pane: u32) -> Result<Vec<u8>> {
    let mut hint = Vec::new();

    open_below(home, &format!(".claude/copy/claude-jail-{pane}"))
        .and_then(|file| {
            // An earlier hint is that of another session, whose process had the same id.
            let written = file.metadata()?.modified()?;

            ensure!(
                started(pane).is_some_and(|start| written >= start - CLOCK_STEP),
                NO_ANSWER
            );
            Ok(file.take(MAX_HINT + 1).read_to_end(&mut hint)?)
        })
        .context("the session's hint cannot be read")?;
    ensure!(
        hint.len() as u64 <= MAX_HINT,
        "the session's hint is too large, so it is refused"
    );

    Ok(hint)
}

// When the process `pid` started.
fn started(pid: u32) -> Option<SystemTime> {
    let stat = fs::read(format!("/proc/{pid}/stat")).ok()?;
    let stat = String::from_utf8_lossy(&stat);
    // Field 22; the name in field 2 can hold spaces and brackets.
    let ticks: u64 = stat
        .rsplit_once(')')?
        .1
        .split_whitespace()
        .nth(19)?
        .parse()
        .ok()?;
    let rate = u64::try_from(sysconf(SysconfVar::CLK_TCK).ok()??).ok()?;
    let start = Duration::from_millis(ticks.checked_mul(1000)?.checked_div(rate)?);
    let now = SystemTime::now();

    now.checked_sub(boottime().saturating_sub(start))
}

// The path below `home` that `hint` holds.
fn transcript_path<'a>(home: &Path, hint: &'a [u8]) -> Option<&'a str> {
    let hint = str::from_utf8(hint).ok()?;
    let path = hint
        .strip_suffix('\n')
        .unwrap_or(hint)
        .strip_prefix(home.to_str()?.trim_end_matches('/'))?
        .strip_prefix('/')?;
    let (project, file) = path.strip_prefix(".claude/projects/")?.split_once('/')?;
    let named = !matches!(project, "" | "." | "..")
        && project
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));

    (named && is_uuid(file.strip_suffix(".jsonl")?)).then_some(path)
}

// Opens the regular file `path` of this user without following a symlink below `home` or blocking.
fn open_below(home: &File, path: &str) -> Result<File> {
    let how = OpenHow::new()
        .flags(OFlag::O_RDONLY | OFlag::O_NONBLOCK | OFlag::O_NOCTTY | OFlag::O_CLOEXEC)
        .resolve(ResolveFlag::RESOLVE_BENEATH | ResolveFlag::RESOLVE_NO_SYMLINKS);
    let file = match openat2(home, path, how) {
        Ok(file) => File::from(file),
        Err(Errno::ENOENT) => bail!(NO_ANSWER),
        Err(Errno::ELOOP) => bail!("its path holds a symlink"),
        Err(e) => return Err(io::Error::from(e).into()),
    };
    let meta = file.metadata()?;

    ensure!(meta.is_file(), "it is not a regular file");
    ensure!(
        meta.uid() == geteuid().as_raw(),
        "it belongs to another user"
    );

    Ok(file)
}

// The last `TAIL` bytes of `file`, without the line they start in.
fn read_tail(mut file: File) -> io::Result<Vec<u8>> {
    let start = file.metadata()?.len().saturating_sub(TAIL);
    let mut tail = Vec::new();

    file.seek(SeekFrom::Start(start))?;
    file.take(TAIL).read_to_end(&mut tail)?;

    if start > 0 {
        let partial = tail.split_inclusive(|&b| b == b'\n').next();

        tail.drain(..partial.map_or(0, <[u8]>::len));
    }

    Ok(tail)
}

#[derive(Deserialize)]
struct Line {
    r#type: String,
    #[serde(default, rename = "isSidechain")]
    is_sidechain: bool,
    timestamp: Option<String>,
    message: Message,
}

#[derive(Deserialize)]
struct Message {
    content: Vec<Content>,
}

#[derive(Deserialize)]
struct Content {
    r#type: String,
    text: Option<String>,
}

impl Line {
    fn texts(&self) -> Vec<&str> {
        self.message
            .content
            .iter()
            .filter(|content| content.r#type == "text")
            .filter_map(|content| content.text.as_deref())
            .collect()
    }
}

fn parse(transcript: &[u8]) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();
    let mut answers = 0;

    for line in transcript.rsplit(|&b| b == b'\n') {
        let Ok(line) = serde_json::from_slice::<Line>(line) else {
            continue;
        };
        let texts = line.texts();

        // Claude Code writes each tool call as a message of its own, which is no answer.
        if line.r#type != "assistant" || line.is_sidechain || texts.is_empty() {
            continue;
        }

        let answered = line.timestamp.as_deref().and_then(|time| time.parse().ok());

        for (kind, raw) in texts.into_iter().flat_map(markdown::items) {
            let text = Clean::new(&raw);

            if text.text().trim().is_empty()
                || entries.iter().any(|old| old.text.text() == text.text())
            {
                continue;
            }

            entries.push(Entry {
                kind,
                text,
                answered,
            });

            if entries.len() == MAX_ENTRIES {
                return entries;
            }
        }

        answers += 1;

        if answers == MAX_ANSWERS {
            break;
        }
    }

    entries
}

#[cfg(test)]
mod tests {
    use std::env;
    use std::fs::{self, DirBuilder};
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;
    use std::process;
    use std::time::Instant;

    use nix::sys::stat::Mode;
    use nix::unistd::mkfifo;
    use serde_json::json;

    use super::*;

    const PROJECT: &str = ".claude/projects/-home-me-demo";
    const TRANSCRIPT: &str =
        ".claude/projects/-home-me-demo/01234567-89ab-cdef-0123-456789abcdef.jsonl";

    /// A home directory with the hint and the transcript of one session, gone when the test ends.
    struct Home(PathBuf);

    impl Home {
        fn new() -> Self {
            let home = Self(
                fs::canonicalize(env::temp_dir())
                    .unwrap()
                    .join(test_support::unique("claude-copy")),
            );
            let mut dirs = DirBuilder::new();

            dirs.recursive(true);
            dirs.create(home.0.join(PROJECT)).unwrap();
            dirs.create(home.0.join(".claude/copy")).unwrap();
            home.write(TRANSCRIPT, &answer("```\nls\n```"));
            home.hint(TRANSCRIPT);

            home
        }

        fn write(&self, path: &str, content: &str) {
            fs::write(self.0.join(path), content).unwrap();
            self.date(path, SystemTime::now());
        }

        fn date(&self, path: &str, time: SystemTime) {
            File::options()
                .write(true)
                .open(self.0.join(path))
                .and_then(|file| file.set_modified(time))
                .unwrap();
        }

        fn hint(&self, path: &str) {
            self.write(&hint_path(), &format!("{}\n", self.0.join(path).display()));
        }

        fn texts(&self) -> Vec<String> {
            texts(&entries(&self.0, process::id()).unwrap())
        }

        fn refusal(&self) -> String {
            format!("{:#}", entries(&self.0, process::id()).unwrap_err())
        }

        /// Replaces `path` by a symlink to where it was moved.
        fn link(&self, path: &str) {
            let (path, moved) = (self.0.join(path), self.0.join("moved"));

            fs::rename(&path, &moved).unwrap();
            symlink(&moved, &path).unwrap();
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// The hint of a session whose claude-jail is this process.
    fn hint_path() -> String {
        format!(".claude/copy/claude-jail-{}", process::id())
    }

    fn texts(entries: &[Entry]) -> Vec<String> {
        entries
            .iter()
            .map(|entry| entry.text.text().to_owned())
            .collect()
    }

    fn line(text: &str) -> serde_json::Value {
        json!({
            "type": "assistant",
            "isSidechain": false,
            "timestamp": "2027-01-02T07:34:10.687Z",
            "message": {"id": "m", "content": [{"type": "text", "text": text}]},
        })
    }

    fn answer(text: &str) -> String {
        format!("{}\n", line(text))
    }

    #[test]
    fn the_hint_leads_to_the_transcript() {
        let home = Home::new();

        assert_eq!(home.texts(), ["ls"]);
        home.write(&hint_path(), home.0.join(TRANSCRIPT).to_str().unwrap());
        assert_eq!(home.texts(), ["ls"]);
    }

    #[test]
    fn transcript_path_refuses_every_other_path() {
        let id = "01234567-89ab-cdef-0123-456789abcdef";
        let home = Path::new("/home/me");

        assert!(transcript_path(home, format!("/home/me/{TRANSCRIPT}").as_bytes()).is_some());
        assert!(
            transcript_path(
                Path::new("/home/me/"),
                format!("/home/me/{TRANSCRIPT}").as_bytes()
            )
            .is_some()
        );

        for path in [
            String::new(),
            "\n".into(),
            TRANSCRIPT.into(),
            format!("/home/me/{TRANSCRIPT}\n\n"),
            format!("/home/me/{TRANSCRIPT}\n/etc/passwd"),
            format!(" /home/me/{TRANSCRIPT}"),
            format!("/home/me//{TRANSCRIPT}"),
            format!("/home/mee/{TRANSCRIPT}"),
            format!("/home/me/../you/{TRANSCRIPT}"),
            format!("/home/me/.claude/projects/../{id}.jsonl"),
            format!("/home/me/.claude/projects/./{id}.jsonl"),
            format!("/home/me/.claude/projects//{id}.jsonl"),
            format!("/home/me/.claude/projects/{id}.jsonl"),
            format!("/home/me/.claude/projects/a/b/{id}.jsonl"),
            format!("/home/me/.claude/projects/a b/{id}.jsonl"),
            format!("/home/me/.claude/projects/ä/{id}.jsonl"),
            format!("/home/me/.claude/projects/a\x1b[2J/{id}.jsonl"),
            format!("/home/me/.claude/projects/a/{id}.json"),
            format!("/home/me/.claude/projects/a/{id}x.jsonl"),
            format!("/home/me/.claude/projects/a/{id}\0.jsonl"),
            "/home/me/.claude/projects/a/0123456789abcdef.jsonl".into(),
            "/home/me/.claude/projects/a/../../../.ssh/id_ed25519".into(),
        ] {
            assert_eq!(transcript_path(home, path.as_bytes()), None, "{path:?}");
        }

        assert_eq!(transcript_path(home, b"/home/me/\xff"), None);
    }

    #[test]
    fn a_symlink_in_any_component_is_refused() {
        for path in [
            ".claude",
            ".claude/copy",
            &hint_path(),
            ".claude/projects",
            PROJECT,
            TRANSCRIPT,
        ] {
            let home = Home::new();

            home.link(path);
            assert!(
                home.refusal().ends_with("its path holds a symlink"),
                "{path}"
            );
        }
    }

    #[test]
    fn what_is_no_regular_file_is_refused_without_waiting() {
        for path in [&*hint_path(), TRANSCRIPT] {
            let home = Home::new();
            let file = home.0.join(path);
            let start = Instant::now();

            fs::remove_file(&file).unwrap();
            mkfifo(&file, Mode::S_IRWXU).unwrap();
            assert!(
                home.refusal().ends_with("it is not a regular file"),
                "{path}"
            );
            fs::remove_file(&file).unwrap();
            fs::create_dir(&file).unwrap();
            assert!(
                home.refusal().ends_with("it is not a regular file"),
                "{path}"
            );
            assert!(start.elapsed() < Duration::from_secs(10));
        }
    }

    #[test]
    fn a_missing_or_large_hint_has_a_plain_message() {
        let home = Home::new();

        home.write(&hint_path(), &"x".repeat(5000));
        assert_eq!(
            home.refusal(),
            "the session's hint is too large, so it is refused"
        );
        fs::remove_file(home.0.join(hint_path())).unwrap();
        assert_eq!(
            home.refusal(),
            format!("the session's hint cannot be read: {NO_ANSWER}")
        );
    }

    #[test]
    fn a_hint_from_before_the_process_counts_as_missing() {
        let home = Home::new();
        let start = started(process::id()).unwrap();

        assert!(start <= SystemTime::now());
        assert_eq!(started(u32::MAX), None);
        home.date(&hint_path(), start - CLOCK_STEP - Duration::from_secs(5));
        assert_eq!(
            home.refusal(),
            format!("the session's hint cannot be read: {NO_ANSWER}")
        );
        home.date(&hint_path(), start - CLOCK_STEP + Duration::from_secs(5));
        assert_eq!(home.texts(), ["ls"]);
    }

    #[test]
    fn a_refused_path_is_not_repeated() {
        let home = Home::new();

        home.hint("\x1b[2J/x");
        assert_eq!(
            home.refusal(),
            "the session's hint names no transcript of Claude Code, so it is refused"
        );
    }

    #[test]
    fn only_the_end_of_a_large_transcript_is_read() {
        let home = Home::new();
        let tail = usize::try_from(TAIL).unwrap();
        let last = answer("```\nlast\n```");
        let cut = answer(&format!("```\ncut\n```\n{}", "x".repeat(tail)));

        home.write(TRANSCRIPT, &format!("{cut}{last}"));
        assert_eq!(home.texts(), ["last"]);

        let whole = answer("```\nwhole\n```");
        let filler = "x".repeat(tail - whole.len() - 1);

        home.write(TRANSCRIPT, &format!("{whole}{filler}\n"));
        assert_eq!(home.texts(), ["whole"]);
        home.write(TRANSCRIPT, &format!("{whole}{filler}x\n"));
        assert!(home.texts().is_empty());
        home.write(TRANSCRIPT, &"x".repeat(tail + 1));
        assert!(home.texts().is_empty());
    }

    #[test]
    fn parse_takes_only_answers_of_the_session_itself() {
        let mut sidechain = line("```\nsidechain\n```");
        let mut odd = sidechain.clone();
        let mut user = line("```\nuser\n```");
        let mut thinking = line("```\nthinking\n```");
        let mut bare = line("```\nbare\n```");

        sidechain["isSidechain"] = json!(true);
        odd["isSidechain"] = json!("no");
        user["type"] = json!("user");
        thinking["message"]["content"][0]["type"] = json!("thinking");
        bare.as_object_mut().unwrap().remove("isSidechain");

        let transcript = format!(
            "{bare}\n{sidechain}\n{odd}\n{user}\n{thinking}\n{{\"type\":\"assistant\"}}\n\n\
             {{\"type\":\"user\",\"message\":{{\"content\":\"x\"}}}}\n{}{{\"type\":\"assis",
            answer("```\nlast\n```\nhttps://a.example")
        );

        assert_eq!(
            texts(&parse(transcript.as_bytes())),
            ["last", "https://a.example", "bare"]
        );
    }

    #[test]
    fn parse_stops_at_the_limits() {
        let answers: String = (0..30).map(|i| answer(&format!("```\n{i}\n```"))).collect();
        let found = texts(&parse(answers.as_bytes()));

        assert_eq!(found.len(), MAX_ANSWERS);
        assert_eq!((&*found[0], &*found[19]), ("29", "10"));

        let blocks: String = (0..60).map(|i| format!("```\n{i}\n```\n")).collect();

        assert_eq!(parse(answer(&blocks).as_bytes()).len(), MAX_ENTRIES);
    }

    #[test]
    fn tool_calls_do_not_count_as_answers() {
        let mut call = line("");

        call["message"]["content"] = json!([{"type": "tool_use", "name": "Bash", "input": {}}]);

        let calls = format!("{call}\n").repeat(40);
        let transcript = format!("{}{calls}", answer("```\nls\n```"));

        assert_eq!(texts(&parse(transcript.as_bytes())), ["ls"]);
    }

    #[test]
    fn a_text_over_the_limit_is_too_large() {
        for (length, too_large) in [(MAX_TEXT, false), (MAX_TEXT + 1, true)] {
            let entries = parse(answer(&format!("```\n{}\n```", "x".repeat(length))).as_bytes());

            assert_eq!(entries[0].text.text().len(), length);
            assert_eq!(entries[0].is_too_large(), too_large);
        }
    }

    #[test]
    fn an_entry_is_listed_once_and_cleaned() {
        let mut last = line("```\nls \u{202e}x\n```\n```\n\u{200b}\n\n```\n```\nls x\n```");

        last["timestamp"] = json!("yesterday\x1b[2J");

        let transcript = format!("{}{last}\n", answer("```\nls x\n```"));
        let entries = parse(transcript.as_bytes());

        assert_eq!(texts(&entries), ["ls x"]);
        assert_eq!(entries[0].kind, Kind::Code);
        assert_eq!(entries[0].text.removed(), 1);
        assert_eq!(entries[0].answered, None);
    }
}
