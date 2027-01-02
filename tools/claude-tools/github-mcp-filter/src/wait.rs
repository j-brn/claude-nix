//! The tool `wait_for_run`: asks GitHub until workflow runs have ended.

use std::collections::{BTreeMap, HashMap};
use std::num::NonZeroU64;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::time::{self, Instant};

use crate::github::{GitHub, Listed, MAX_ENTRIES, RequestError, read};
use crate::policy::typed;
use crate::repository::{CommitSha, Repository};

pub(crate) const TOOL: &str = "wait_for_run";

const MAX_MINUTES: u32 = 25;
// In seconds, as the limits below.
const INTERVAL: u32 = 30;
const POLL_LIMIT: u32 = 60;
const LAST_POLL_LIMIT: u32 = 10;
const APPEARANCE: u32 = 120;
/// How many polls in a row may fail before the wait gives up at the next.
const TOLERATED: u32 = 3;

const DESCRIPTION: &str = "Waits until a GitHub Actions workflow run has ended, or all runs of a \
    commit, and returns each run with its conclusion and its failed jobs. Name either run_id or \
    head_sha. With head_sha, which has to be pushed, the wait ends when no run appears within 2 \
    minutes. It also ends, with the outcome needs_approval, when only runs are left that wait for \
    a person. Other calls can run during the wait.";

/// The entry of the tool in the list the session gets; `missing` says why the read tools are not in
/// that list.
pub(crate) fn tool(missing: Option<&str>) -> Value {
    let missing = missing.map_or_else(String::new, |reason| {
        format!(
            " The tools that read issues, pull requests and runs are missing, since {reason}; \
             reconnect this MCP server to try again."
        )
    });

    json!({
        "name": TOOL,
        "description": format!("{DESCRIPTION}{missing}"),
        "inputSchema": {
            "type": "object",
            "properties": {
                "owner": {"type": "string", "description": "Repository owner"},
                "repo": {"type": "string", "description": "Repository name"},
                "run_id": {"type": "integer", "minimum": 1, "description": "Workflow run ID"},
                "head_sha": {
                    "type": "string",
                    "pattern": "^[0-9a-f]{40}$",
                    "description": "Full SHA of a pushed commit",
                },
                "minutes": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_MINUTES,
                    "default": MAX_MINUTES,
                    "description": "How long to wait at most",
                },
            },
            "required": ["owner", "repo"],
            "additionalProperties": false,
        },
        "annotations": {"title": "Wait for GitHub Actions runs", "readOnlyHint": true},
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Arguments {
    run_id: Option<NonZeroU64>,
    head_sha: Option<CommitSha>,
    minutes: Option<u32>,
}

enum Target {
    Run(NonZeroU64),
    Commit(CommitSha),
}

/// What to wait for, and for how long.
pub(crate) struct Wait {
    repository: Repository,
    target: Target,
    minutes: u32,
}

impl Wait {
    pub(crate) fn from_arguments(mut arguments: Map<String, Value>) -> Result<Self, String> {
        let repository = Repository::take(&mut arguments)?;
        let arguments: Arguments = typed(arguments)?;
        let target = match (arguments.run_id, arguments.head_sha) {
            (Some(id), None) => Target::Run(id),
            (None, Some(sha)) => Target::Commit(sha),
            _ => return Err("name exactly one of run_id and head_sha".into()),
        };
        let minutes = arguments.minutes.unwrap_or(MAX_MINUTES);

        if !(1..=MAX_MINUTES).contains(&minutes) {
            return Err(format!("minutes must be from 1 to {MAX_MINUTES}"));
        }

        Ok(Self {
            repository,
            target,
            minutes,
        })
    }

    /// Waits for the end of the runs and reports on them; every limit counts in `second`s.
    pub(crate) async fn run(&self, github: &GitHub, second: Duration) -> Result<Value, String> {
        let start = Instant::now();
        let deadline = start + second * 60 * self.minutes;
        let mut watch = Watch::new(github, self);
        let mut failed = 0;

        loop {
            let now = Instant::now();
            let left = deadline.saturating_duration_since(now);
            let limit = left.clamp(second * LAST_POLL_LIMIT, second * POLL_LIMIT);
            let problem = match watch.poll(now + limit).await {
                Ok(()) => {
                    failed = 0;

                    if let Some(outcome) = watch.outcome() {
                        return Ok(watch.report(outcome, None));
                    }

                    if watch.runs.is_empty() && start.elapsed() >= second * APPEARANCE {
                        let note = "no workflow run of this commit has appeared within 2 minutes";

                        return Ok(watch.report("no_runs", Some(note.into())));
                    }

                    None
                }
                Err(e) if failed == TOLERATED || !e.is_transient() => return Err(e.to_string()),
                Err(e) => {
                    failed += 1;
                    Some(e)
                }
            };

            if Instant::now() >= deadline {
                let note = match problem {
                    Some(e) if watch.runs.is_empty() => return Err(e.to_string()),
                    Some(e) => Some(format!("the last poll failed, so this is older: {e}")),
                    None if watch.runs.is_empty() => {
                        Some("no workflow run of this commit has appeared yet".into())
                    }
                    None if watch.still_running().is_empty() => {
                        Some("every run had ended at the last poll, but none confirmed it".into())
                    }
                    None => None,
                };

                return Ok(watch.report("time_over", note));
            }

            time::sleep_until(deadline.min(Instant::now() + second * INTERVAL)).await;
        }
    }
}

#[derive(Deserialize, PartialEq, Serialize)]
struct Run {
    id: u64,
    name: Option<String>,
    event: Option<String>,
    status: Option<String>,
    conclusion: Option<String>,
    run_attempt: Option<u64>,
    html_url: Option<String>,
}

impl Run {
    fn ended(&self) -> bool {
        self.status.as_deref() == Some("completed") && !self.needs_approval()
    }

    /// Whether the run waits for a person: `waiting` is the status before a protected deployment,
    /// `action_required` the conclusion of a run that a maintainer has to approve first.
    fn needs_approval(&self) -> bool {
        self.status.as_deref() == Some("waiting")
            || [&self.status, &self.conclusion]
                .iter()
                .any(|state| state.as_deref() == Some("action_required"))
    }
}

#[derive(Deserialize, Serialize)]
struct Job {
    id: u64,
    name: Option<String>,
    conclusion: Option<String>,
    html_url: Option<String>,
}

fn is_failure(conclusion: Option<&str>) -> bool {
    !matches!(conclusion, None | Some("success" | "skipped" | "neutral"))
}

async fn until<T>(
    deadline: Instant,
    request: impl Future<Output = Result<T, RequestError>>,
) -> Result<T, RequestError> {
    time::timeout_at(deadline, request)
        .await
        .unwrap_or_else(|_| Err(RequestError::Failed("no answer in time".into())))
}

/// What the polls of a wait have found.
struct Watch<'a> {
    github: &'a GitHub,
    wait: &'a Wait,
    runs: BTreeMap<u64, Run>,
    runs_cut: bool,
    /// Whether the last two polls found the same runs in the same state.
    repeated: bool,
    /// The failed jobs by run and attempt, with whether the list of jobs was cut.
    failed_jobs: HashMap<(u64, Option<u64>), (Vec<Job>, bool)>,
    /// Which jobs the last poll could not read, and why.
    unread: Vec<String>,
}

impl<'a> Watch<'a> {
    fn new(github: &'a GitHub, wait: &'a Wait) -> Self {
        Self {
            github,
            wait,
            runs: BTreeMap::new(),
            runs_cut: false,
            repeated: false,
            failed_jobs: HashMap::new(),
            unread: Vec::new(),
        }
    }

    async fn poll(&mut self, deadline: Instant) -> Result<(), RequestError> {
        let repository = &self.wait.repository;
        let listed: Listed<Run> = match &self.wait.target {
            Target::Run(id) => Listed {
                entries: vec![read(
                    until(deadline, self.github.run(repository, *id)).await?,
                )?],
                cut: false,
            },
            Target::Commit(sha) => until(deadline, self.github.runs(repository, sha)).await?,
        };
        let runs = listed
            .entries
            .into_iter()
            .map(|run| (run.id, run))
            .collect();

        self.repeated = runs == self.runs;
        self.runs = runs;
        self.runs_cut = listed.cut;
        self.unread.clear();

        for run in self.runs.values().filter(|run| run.ended()) {
            let attempt = (run.id, run.run_attempt);

            if !is_failure(run.conclusion.as_deref()) || self.failed_jobs.contains_key(&attempt) {
                continue;
            }

            match until(deadline, self.failed_jobs_of(run.id)).await {
                Ok(jobs) => {
                    self.failed_jobs.insert(attempt, jobs);
                }
                Err(e) => self
                    .unread
                    .push(format!("the jobs of run {} could not be read: {e}", run.id)),
            }
        }

        Ok(())
    }

    async fn failed_jobs_of(&self, run: u64) -> Result<(Vec<Job>, bool), RequestError> {
        let mut listed: Listed<Job> = self.github.jobs(&self.wait.repository, run).await?;

        listed
            .entries
            .retain(|job| is_failure(job.conclusion.as_deref()));

        Ok((listed.entries, listed.cut))
    }

    /// How the wait ends, once nothing is left to wait for. One poll alone does not tell: right
    /// after a rerun, GitHub may still show the attempt before, and a run may start another.
    fn outcome(&self) -> Option<&'static str> {
        let mut runs = self.runs.values();

        if !self.repeated
            || self.runs.is_empty()
            || !runs.all(|run| run.ended() || run.needs_approval())
        {
            return None;
        }

        Some(if self.runs.values().any(Run::needs_approval) {
            "needs_approval"
        } else {
            "completed"
        })
    }

    fn still_running(&self) -> Vec<u64> {
        let running = self.runs.values().filter(|run| !run.ended());

        running.map(|run| run.id).collect()
    }

    fn report(&self, outcome: &str, note: Option<String>) -> Value {
        let mut notes: Vec<String> = note.into_iter().chain(self.unread.clone()).collect();

        if self.runs_cut {
            notes.push(format!("only the newest {MAX_ENTRIES} runs were read"));
        }

        let runs: Vec<Value> = self
            .runs
            .values()
            .map(|run| {
                let mut entry = json!(run);

                if let Some((jobs, cut)) = self.failed_jobs.get(&(run.id, run.run_attempt)) {
                    entry["failed_jobs"] = json!(jobs);

                    if *cut {
                        notes.push(format!(
                            "only the first {MAX_ENTRIES} jobs of run {} were read",
                            run.id
                        ));
                    }
                }

                entry
            })
            .collect();
        json!({
            "outcome": outcome,
            "runs": runs,
            "still_running": self.still_running(),
            "notes": notes,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

    fn wait(arguments: Value) -> Result<Wait, String> {
        Wait::from_arguments(arguments.as_object().unwrap().clone())
    }

    #[test]
    fn a_wait_names_one_target_and_up_to_25_minutes() {
        let run = json!({"owner": "o", "repo": "r", "run_id": 1, "minutes": 1});
        let commit = json!({"owner": "o", "repo": "r", "head_sha": SHA});

        assert_eq!(wait(run).unwrap().minutes, 1);
        assert_eq!(wait(commit).unwrap().minutes, 25);
    }

    #[test]
    fn other_arguments_are_refused() {
        for (key, value) in [
            ("owner", json!("o/p")),
            ("owner", json!(1)),
            ("repo", json!("..")),
            ("run_id", json!(0)),
            ("run_id", json!(-1)),
            ("run_id", json!(1.0)),
            ("run_id", json!("1")),
            ("run_id", json!(null)),
            ("head_sha", json!(SHA)),
            ("head_sha", json!(null)),
            ("minutes", json!(0)),
            ("minutes", json!(26)),
            ("minutes", json!("1")),
            ("minutes", json!(null)),
            ("branch", json!("main")),
        ] {
            let mut arguments = json!({"owner": "o", "repo": "r", "run_id": 1});

            arguments[key] = value.clone();
            assert!(wait(arguments).is_err(), "{key}: {value}");
        }

        for arguments in [
            json!({"owner": "o", "repo": "r"}),
            json!({"owner": "o", "repo": "r", "head_sha": "main"}),
            json!({"owner": "o", "run_id": 1}),
            json!({"repo": "r", "run_id": 1}),
        ] {
            assert!(wait(arguments.clone()).is_err(), "{arguments}");
        }
    }
}
