//! The published revisions, their verdicts and the result lines `wait` delivers.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::fs;
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::files;

const KEEP: usize = 10;
const MAX_FILE: u64 = 256 << 10;

#[derive(Deserialize)]
struct Manifest {
    #[serde(rename = "title")]
    _title: String,
    stage: String,
    spec: Option<String>,
    artifacts: Vec<Artifact>,
}

#[derive(Deserialize)]
struct Artifact {
    file: String,
    stage: String,
    variant: Option<String>,
    title: String,
    #[serde(rename = "group")]
    _group: Option<String>,
    #[serde(rename = "note")]
    _note: Option<String>,
    #[serde(rename = "viewport")]
    _viewport: Option<Viewport>,
    #[serde(rename = "theme")]
    _theme: Option<Theme>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Viewport {
    Desktop,
    Phone,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Theme {
    Light,
    Dark,
}

struct Revision {
    number: u64,
    manifest: Value,
    stage: String,
    artifacts: Vec<Artifact>,
    spec: Option<String>,
    verdict: Option<Verdict>,
    delivered: bool,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Approve,
    Feedback,
    #[serde(rename = "none", skip_deserializing)]
    NoVerdict,
}

#[derive(Serialize)]
struct Verdict {
    verdict: Kind,
    variant: Option<String>,
    comment: String,
    comments: Vec<Comment>,
}

#[derive(Serialize)]
struct Comment {
    file: String,
    title: String,
    text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    area: Option<Area>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Area {
    revision: u64,
    rect: [u32; 4],
    size: [u32; 2],
    #[serde(skip_serializing_if = "Option::is_none")]
    theme: Option<Theme>,
    #[serde(skip_serializing_if = "Option::is_none")]
    navigated: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reported_by_mockup: Option<Reported>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Reported {
    scroll: [u32; 2],
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<String>,
    elements: Vec<Element>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Element {
    selector: String,
    text: String,
}

#[derive(Serialize)]
struct Line<'a> {
    task: &'a str,
    revision: u64,
    stage: &'a str,
    #[serde(flatten)]
    verdict: &'a Verdict,
}

impl<'a> Line<'a> {
    /// Without a `revision`, the line has number 0 and an empty stage.
    fn new(task: &'a str, revision: Option<&'a Revision>, verdict: &'a Verdict) -> Self {
        Self {
            task,
            revision: revision.map_or(0, |r| r.number),
            stage: revision.map_or("", |r| &r.stage),
            verdict,
        }
    }
}

#[derive(Serialize)]
struct Decided<'a> {
    state: Kind,
    revision: u64,
    result: Line<'a>,
}

/// The body of `POST /__dr/verdict`.
#[derive(Deserialize)]
pub(crate) struct Form {
    revision: u64,
    verdict: Kind,
    variant: Option<String>,
    comment: Option<String>,
    comments: Option<Vec<FormComment>>,
}

#[derive(Deserialize)]
struct FormComment {
    file: String,
    text: String,
    area: Option<Area>,
}

/// Why a verdict was not taken.
pub(crate) enum Refused {
    Invalid(String),
    /// The revision is not the current one or has a verdict already.
    Conflict(String),
}

/// What the page knows: the kept revisions, oldest first, and the waits on them.
pub(crate) struct State {
    revisions: VecDeque<Revision>,
    pub(crate) ending: bool,
    pub(crate) waiting: usize,
    /// The number of the newest wait, the only one a verdict goes to.
    pub(crate) newest: u64,
    /// The last publish or verdict.
    pub(crate) active: Instant,
}

/// Creates `data` with an empty `r` and an `incoming` that keeps what was copied in already.
pub(crate) fn prepare(data: &Path) -> io::Result<()> {
    fs::create_dir_all(data.join("incoming"))?;
    // Revisions start at 1 again, so directories of an earlier run must not be served.
    empty(&data.join("r"))
}

fn empty(dir: &Path) -> io::Result<()> {
    match fs::remove_dir_all(dir) {
        Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
        _ => {}
    }

    fs::create_dir(dir)
}

fn check(incoming: &Path) -> Result<Revision> {
    let raw = files::read(incoming, "review.json", MAX_FILE)?;
    let manifest: Value = serde_json::from_slice(&raw).context("review.json is not JSON")?;
    let parsed = Manifest::deserialize(&manifest).context("review.json")?;
    let mut seen = HashSet::new();

    for artifact in &parsed.artifacts {
        let file = &artifact.file;

        ensure!(seen.insert(file), "{file} is listed twice");
        ensure!(
            files::content_type(file).is_some(),
            "{file} is not a type the page shows"
        );
        files::regular(incoming, file)
            .with_context(|| format!("{file} is not a regular file with a plain name"))?;
    }

    let spec = parsed
        .spec
        .as_deref()
        .map(|spec| {
            String::from_utf8(files::read(incoming, spec, MAX_FILE)?)
                .with_context(|| format!("{spec} is not UTF-8 text"))
        })
        .transpose()?;

    Ok(Revision {
        number: 0,
        manifest,
        stage: parsed.stage,
        artifacts: parsed.artifacts,
        spec,
        verdict: None,
        delivered: false,
    })
}

impl Revision {
    fn check_pick(&self, verdict: Kind, variant: Option<&str>) -> Result<(), Refused> {
        let variants: BTreeSet<&str> = self
            .artifacts
            .iter()
            .filter(|a| a.stage == self.stage)
            .filter_map(|a| a.variant.as_deref())
            .collect();

        match variant {
            Some(variant) if !variants.contains(variant) => Err(Refused::Invalid(format!(
                "{variant} is not a variant of stage {}",
                self.stage
            ))),
            None if matches!(verdict, Kind::Approve) && variants.len() > 1 => Err(
                Refused::Invalid("approving a stage with several variants needs a pick".into()),
            ),
            _ => Ok(()),
        }
    }

    fn comments(&self, comments: Vec<FormComment>) -> Result<Vec<Comment>, Refused> {
        let mut per_file = HashMap::new();
        let mut total = 0;

        comments
            .into_iter()
            .map(|c| {
                let artifact = self
                    .artifacts
                    .iter()
                    .find(|a| a.file == c.file)
                    .ok_or_else(|| {
                        Refused::Invalid(format!("{} is not an artifact of this revision", c.file))
                    })?;

                if let Some(area) = &c.area {
                    let n = per_file.entry(c.file.clone()).or_insert(0);

                    *n += 1;
                    total += 1;
                    check_area(area, c.file.ends_with(".html"), self.number, *n, total)
                        .map_err(|e| Refused::Invalid(format!("area {n} on {}: {e}", c.file)))?;
                }

                Ok(Comment {
                    title: artifact.title.clone(),
                    file: c.file,
                    text: c.text,
                    area: c.area,
                })
            })
            .collect()
    }
}

fn check_area(area: &Area, mockup: bool, current: u64, on_file: usize, total: usize) -> Result<()> {
    let [x, y, w, h] = area.rect;
    let [width, height] = area.size;
    // Subtracts after the bound check, so no rectangle can overflow.
    let fits = |at: u32, len: u32, size: u32| len >= 1 && len <= size && at <= size - len;

    ensure!(on_file <= 20, "more than 20 areas on one file");
    ensure!(total <= 200, "more than 200 areas in the verdict");
    ensure!(
        (1..=current).contains(&area.revision),
        "revision {} is not one of 1 to {current}",
        area.revision
    );
    ensure!(
        (1..=1_000_000).contains(&width) && (1..=1_000_000).contains(&height),
        "size is not within 1 to 1000000"
    );
    ensure!(
        fits(x, w, width) && fits(y, h, height),
        "rect does not lie inside size"
    );
    ensure!(
        area.theme.is_some() == mockup && area.navigated.is_some() == mockup,
        "theme and navigated are required on a mockup and absent otherwise"
    );

    let Some(reported) = &area.reported_by_mockup else {
        return Ok(());
    };

    ensure!(mockup, "reported_by_mockup is only for a mockup");
    ensure!(
        reported.scroll.iter().all(|&s| s <= 10_000_000),
        "scroll is above 10000000"
    );
    ensure!(
        reported
            .path
            .as_deref()
            .is_none_or(|p| p.len() <= 200 && p.ends_with(".html") && files::plain(p)),
        "path is not a plain path of an .html file of at most 200 bytes"
    );
    ensure!(reported.elements.len() <= 4, "more than 4 elements");
    ensure!(
        reported
            .elements
            .iter()
            .all(|e| shown(&e.selector, 100) && shown(&e.text, 80)),
        "a selector longer than 100 or a text longer than 80 characters, or an invisible character"
    );

    Ok(())
}

fn shown(s: &str, max: usize) -> bool {
    s.chars().count() <= max
        && !s.chars().any(|c| {
            c.is_control()
                || matches!(c, '\u{AD}' | '\u{61C}' | '\u{180E}' | '\u{200B}'..='\u{200F}'
                    | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FE00}'..='\u{FE0F}'
                    | '\u{FEFF}' | '\u{FFF9}'..='\u{FFFB}' | '\u{E0000}'..='\u{E007F}'
                    | '\u{E0100}'..='\u{E01EF}')
        })
}

impl State {
    pub(crate) fn new() -> Self {
        Self {
            revisions: VecDeque::new(),
            ending: false,
            waiting: 0,
            newest: 0,
            active: Instant::now(),
        }
    }

    fn current(&self) -> u64 {
        self.revisions.back().map_or(0, |r| r.number)
    }

    /// Whether revision `number` is kept.
    pub(crate) fn has(&self, number: u64) -> bool {
        self.revisions.iter().any(|r| r.number == number)
    }

    /// Checks `incoming` in `data` and moves it to `r/<n>` as the next revision; `incoming`
    /// is empty afterwards either way. Returns the revision number and the directory of the
    /// revision dropped to keep ten, which the caller removes.
    pub(crate) fn publish(&mut self, data: &Path) -> Result<(u64, Option<PathBuf>)> {
        let incoming = data.join("incoming");
        let number = self.current() + 1;
        let checked = check(&incoming).and_then(|revision| {
            fs::rename(&incoming, data.join("r").join(number.to_string()))
                .context("moving incoming")?;
            Ok(revision)
        });

        // The next publish fails on its own if `incoming` is still unusable.
        if let Err(e) = empty(&incoming) {
            // A closed stderr must not panic while the state lock is held.
            let _ = writeln!(io::stderr(), "design-review-server: emptying incoming: {e}");
        }

        self.revisions.push_back(Revision { number, ..checked? });
        self.active = Instant::now();

        let dropped = (self.revisions.len() > KEEP).then(|| {
            let oldest = self.revisions.pop_front().expect("more than KEEP are kept");

            data.join("r").join(oldest.number.to_string())
        });

        Ok((number, dropped))
    }

    /// Takes `form` as the verdict on the current revision.
    pub(crate) fn decide(&mut self, form: Form) -> Result<(), Refused> {
        if self.ending {
            return Err(Refused::Conflict("the review is ending".into()));
        }

        let Some(revision) = self
            .revisions
            .back_mut()
            .filter(|r| r.number == form.revision)
        else {
            return Err(Refused::Conflict(format!(
                "revision {} is not the current one",
                form.revision
            )));
        };

        if revision.verdict.is_some() {
            return Err(Refused::Conflict(format!(
                "revision {} has a verdict already",
                form.revision
            )));
        }

        revision.check_pick(form.verdict, form.variant.as_deref())?;

        let comments = revision.comments(form.comments.unwrap_or_default())?;

        revision.verdict = Some(Verdict {
            verdict: form.verdict,
            variant: form.variant,
            comment: form.comment.unwrap_or_default(),
            comments,
        });
        self.active = Instant::now();

        Ok(())
    }

    /// The JSON of `GET /__dr/state`, with `ending` only once the server is ending.
    pub(crate) fn view(&self, task: &str, frame: &str) -> Value {
        let revisions: Vec<Value> = self
            .revisions
            .iter()
            .rev()
            .map(|r| {
                json!({"revision": r.number, "manifest": r.manifest, "spec": r.spec,
                       "verdict": r.verdict})
            })
            .collect();

        let mut view = json!({"task": task, "frame": frame, "current": self.current(),
                              "revisions": revisions});

        if self.ending {
            view["ending"] = true.into();
        }

        view
    }

    /// The result line for wait number `wait`, with the revision whose verdict it delivered.
    /// The newest wait wins: only it gets the current revision's undelivered verdict, and an
    /// older wait gets verdict `none` at once, as every wait does once the server ends.
    pub(crate) fn take(&mut self, task: &str, wait: u64) -> Option<(String, Option<u64>)> {
        let line = |revision: Option<&Revision>, verdict: &Verdict| {
            serde_json::to_string(&Line::new(task, revision, verdict)).expect("a line serialises")
        };

        if wait == self.newest
            && let Some(r) = self.revisions.back_mut()
            && let Some(verdict) = r.verdict.as_ref().filter(|_| !r.delivered)
        {
            r.delivered = true;

            return Some((line(Some(r), verdict), Some(r.number)));
        }

        let none = Verdict {
            verdict: Kind::NoVerdict,
            variant: None,
            comment: String::new(),
            comments: Vec::new(),
        };

        (self.ending || wait != self.newest).then(|| (line(self.revisions.back(), &none), None))
    }

    /// The JSON line of `ctl status`: the current revision's verdict, delivered or not, or `open`.
    /// It is `gone` when no verdict can come: nothing is published, or the server is ending.
    pub(crate) fn status(&self, task: &str) -> String {
        match self.revisions.back().map(|r| (r, r.verdict.as_ref())) {
            Some((r, Some(verdict))) => serde_json::to_string(&Decided {
                state: verdict.verdict,
                revision: r.number,
                result: Line::new(task, Some(r), verdict),
            })
            .expect("a status serialises"),
            Some((r, None)) if !self.ending => {
                format!(r#"{{"state":"open","revision":{}}}"#, r.number)
            }
            _ => r#"{"state":"gone"}"#.into(),
        }
    }

    /// Marks the verdict on revision `number` undelivered again.
    pub(crate) fn restore(&mut self, number: u64) {
        if let Some(r) = self.revisions.iter_mut().find(|r| r.number == number) {
            r.delivered = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ending_server_takes_no_verdict() {
        let mut state = State::new();
        let form =
            |verdict: &str| serde_json::from_value(json!({"revision": 1, "verdict": verdict}));

        state.revisions.push_back(Revision {
            number: 1,
            manifest: Value::Null,
            stage: "layout".into(),
            artifacts: Vec::new(),
            spec: None,
            verdict: None,
            delivered: false,
        });

        assert_eq!(state.view("", "").get("ending"), None);
        assert_eq!(state.status("t"), r#"{"state":"open","revision":1}"#);

        state.ending = true;

        assert_eq!(state.view("", "")["ending"], true);
        assert!(matches!(
            state.decide(form("feedback").unwrap()),
            Err(Refused::Conflict(_))
        ));
        assert!(state.revisions[0].verdict.is_none());
        assert_eq!(state.status("t"), r#"{"state":"gone"}"#);

        state.ending = false;
        assert!(state.decide(form("feedback").unwrap()).is_ok());
        state.ending = true;

        assert_eq!(
            state.status("t"),
            r#"{"state":"feedback","revision":1,"result":{"task":"t","revision":1,"stage":"layout","verdict":"feedback","variant":null,"comment":"","comments":[]}}"#
        );
    }
}
