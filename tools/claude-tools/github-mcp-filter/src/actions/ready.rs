//! What is read from GitHub before a write, what the user is shown of it, and the request.

use std::fmt::{self, Display};

use host_prompt::{WRAP, wrap};
use host_service::{json_string, wrap_words};
use hyper::Method;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Action, Cancel, Dispatch, Kind, Merge, MergeMethod, Rerun};
use crate::github::{GitHub, RequestError, Write, WriteError};
use crate::repository::{CommitSha, GitRef, Repository};

const COMPLETED: &str = "completed";

/// A write whose facts allow it.
pub(crate) struct Ready {
    /// What the user decides by.
    pub(crate) text: String,
    /// The commit it is about, and the base of a merge, for the journal.
    pub(crate) facts: String,
    pub(crate) tip: Option<Tip>,
    pub(crate) write: Write,
}

/// What a merge puts where.
#[derive(Debug, PartialEq)]
pub(crate) struct Tip {
    head: CommitSha,
    base: GitRef,
}

impl Display for Tip {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "head={} base={}", self.head, self.base)
    }
}

#[derive(Deserialize)]
struct Pull {
    state: String,
    merged: bool,
    title: String,
    user: Option<User>,
    head: Head,
    base: Base,
}

#[derive(Deserialize)]
struct User {
    login: String,
}

#[derive(Deserialize)]
struct Head {
    #[serde(rename = "ref")]
    branch: String,
    sha: CommitSha,
    repo: Option<HeadRepository>,
}

#[derive(Deserialize)]
struct HeadRepository {
    full_name: String,
}

impl HeadRepository {
    /// What the user is told of the branch's repository `head`, unless it is `repository` itself.
    fn row(head: Option<&Self>, repository: &Repository) -> Option<String> {
        match head {
            Some(head) if head.full_name.eq_ignore_ascii_case(&repository.to_string()) => None,
            Some(head) => Some(quote("That branch is in the fork", &head.full_name)),
            None => Some("That branch was in a fork that is gone".into()),
        }
    }
}

#[derive(Deserialize)]
struct Base {
    #[serde(rename = "ref")]
    branch: GitRef,
}

#[derive(Deserialize)]
struct Commit {
    sha: CommitSha,
}

#[derive(Deserialize)]
struct Run {
    name: Option<String>,
    event: String,
    status: String,
    head_branch: Option<String>,
    head_repository: Option<HeadRepository>,
    head_sha: CommitSha,
}

#[derive(Deserialize)]
struct Merged {
    merged: bool,
    sha: CommitSha,
}

impl Action {
    /// Reads the facts, and refuses the write when they do not allow it.
    pub(crate) async fn prepare(&self, github: &GitHub) -> Result<Ready, String> {
        let repository = &self.repository;
        let unread =
            |e: RequestError| format!("the facts cannot be read, so nothing was sent: {e}");

        match &self.kind {
            Kind::MergePullRequest(merge) => {
                let pull = github.pull(repository, merge.pull_number).await;

                merge.prepare(repository, pull.map_err(unread)?)
            }
            Kind::RunWorkflow(dispatch) => {
                let commit = github.commit(repository, &dispatch.git_ref).await;

                Ok(dispatch.prepare(repository, &commit.map_err(unread)?))
            }
            Kind::RerunWorkflowRun(rerun) => {
                let run = github.run(repository, rerun.run_id).await;

                rerun.prepare(repository, &run.map_err(unread)?)
            }
            Kind::CancelWorkflowRun(cancel) => {
                let run = github.run(repository, cancel.run_id).await;

                cancel.prepare(repository, &run.map_err(unread)?)
            }
        }
    }

    /// What the session is told about GitHub's `answer` to the request.
    pub(crate) fn report(&self, answer: &Value) -> Result<String, WriteError> {
        let report = match &self.kind {
            Kind::MergePullRequest(_) => match Merged::deserialize(answer) {
                Ok(Merged { merged: true, sha }) => format!("merged as {sha}"),
                _ => {
                    let reason = "GitHub did not confirm the merge";

                    return Err(WriteError::Unknown(reason.into()));
                }
            },
            Kind::RunWorkflow(dispatch) => match answer["workflow_run_id"].as_u64() {
                Some(id) => format!("started, workflow_run_id {id}"),
                None => format!(
                    "started, but GitHub did not name the run; find it with actions_list, method \
                     list_workflow_runs, resource_id {}",
                    dispatch.workflow
                ),
            },
            Kind::RerunWorkflowRun(rerun) => format!("run {} starts again", rerun.run_id),
            Kind::CancelWorkflowRun(cancel) => format!("run {} is being cancelled", cancel.run_id),
        };

        Ok(report)
    }
}

impl Merge {
    fn prepare(&self, repository: &Repository, pull: Pull) -> Result<Ready, String> {
        if pull.merged {
            return Err("the pull request is merged already".into());
        }

        if pull.state != "open" {
            return Err("the pull request is not open".into());
        }

        let Head { branch, sha, repo } = pull.head;
        let base = pull.base.branch;
        let mut rows = vec![
            show("Repository", repository),
            show("Pull request", self.pull_number),
            quote("Title", &pull.title),
            quote_or_none("Author", pull.user.map(|user| user.login).as_deref()),
            quote("Branch", &branch),
        ];

        rows.extend(HeadRepository::row(repo.as_ref(), repository));
        rows.extend([
            show("Goes into", &base),
            show("Head commit", &sha),
            show("Method", self.merge_method),
        ]);
        rows.extend(self.commit_title.as_ref().map(|t| quote("Commit title", t)));
        rows.extend(
            self.commit_message
                .as_ref()
                .map(|m| quote("Commit message", m)),
        );

        let rest = match (self.merge_method, &self.commit_title, &self.commit_message) {
            (MergeMethod::Rebase, ..) => Some("The commits keep their messages."),
            (_, None, None) => Some("GitHub writes the commit message."),
            (_, None, Some(_)) => Some("GitHub writes the commit title."),
            (_, Some(_), None) => Some("GitHub writes the commit message below the title."),
            (_, Some(_), Some(_)) => None,
        };

        rows.extend(rest.map(String::from));

        let mut body =
            json!({"sha": sha.to_string(), "merge_method": self.merge_method.to_string()});

        for (key, text) in [
            ("commit_title", &self.commit_title),
            ("commit_message", &self.commit_message),
        ] {
            if let Some(text) = text {
                body[key] = json!(text);
            }
        }

        let tip = Tip { head: sha, base };

        Ok(Ready {
            text: rows.join("\n"),
            facts: tip.to_string(),
            tip: Some(tip),
            write: Write {
                method: Method::PUT,
                path: format!("/repos/{repository}/pulls/{}/merge", self.pull_number),
                body: body.to_string(),
            },
        })
    }
}

impl Dispatch {
    fn prepare(&self, repository: &Repository, commit: &Commit) -> Ready {
        let Self {
            workflow,
            git_ref,
            inputs,
        } = self;
        let mut rows = vec![
            show("Repository", repository),
            show("Workflow", workflow),
            show("Branch or tag", git_ref),
            show("Its commit now", &commit.sha),
        ];

        if inputs.is_empty() {
            rows.push("No inputs".into());
        }

        for (i, (name, value)) in inputs.iter().enumerate() {
            let input = format!("{}: {}", json_string(name), json_string(value));

            rows.push(format!(
                "Input {} of {}:\n{}",
                i + 1,
                inputs.len(),
                wrap(&input)
            ));
        }

        let warning = "This runs the code of that ref with the repository's secrets. The ref can \
            change until GitHub starts the run.";
        let body = json!({
            "ref": git_ref.to_string(),
            "inputs": inputs,
            "return_run_details": true,
        });

        Ready {
            text: format!("{}\n\n{}", rows.join("\n"), wrap_words(warning, WRAP)),
            facts: format!("sha={}", commit.sha),
            tip: None,
            write: Write {
                method: Method::POST,
                path: format!("/repos/{repository}/actions/workflows/{workflow}/dispatches"),
                body: body.to_string(),
            },
        }
    }
}

impl Rerun {
    fn prepare(&self, repository: &Repository, run: &Run) -> Result<Ready, String> {
        if run.status != COMPLETED {
            return Err("the run has not completed yet, so it cannot run again".into());
        }

        let (jobs, endpoint) = if self.failed_jobs_only {
            ("Only its failed jobs run again.", "rerun-failed-jobs")
        } else {
            ("All its jobs run again.", "rerun")
        };
        let warning =
            format!("{jobs} This runs the code of that commit with the repository's secrets.");

        Ok(Ready {
            text: format!(
                "{}\n\n{}",
                run.describe(repository, self.run_id),
                wrap_words(&warning, WRAP)
            ),
            facts: format!("sha={}", run.head_sha),
            tip: None,
            write: Write {
                method: Method::POST,
                path: format!(
                    "/repos/{repository}/actions/runs/{}/{endpoint}",
                    self.run_id
                ),
                body: String::new(),
            },
        })
    }
}

impl Cancel {
    fn prepare(&self, repository: &Repository, run: &Run) -> Result<Ready, String> {
        if run.status == COMPLETED {
            return Err("the run has completed already".into());
        }

        Ok(Ready {
            text: run.describe(repository, self.run_id),
            facts: format!("sha={}", run.head_sha),
            tip: None,
            write: Write {
                method: Method::POST,
                path: format!("/repos/{repository}/actions/runs/{}/cancel", self.run_id),
                body: String::new(),
            },
        })
    }
}

impl Run {
    fn describe(&self, repository: &Repository, id: impl Display) -> String {
        let mut rows = vec![
            show("Repository", repository),
            show("Run", id),
            quote_or_none("Workflow", self.name.as_deref()),
            quote("Event", &self.event),
            quote_or_none("Branch", self.head_branch.as_deref()),
        ];

        rows.extend(HeadRepository::row(
            self.head_repository.as_ref(),
            repository,
        ));
        rows.push(show("Commit", &self.head_sha));

        rows.join("\n")
    }
}

/// A `value` whose characters were checked, below its label in marked rows.
fn show(label: &str, value: impl Display) -> String {
    format!("{label}:\n{}", wrap(&value.to_string()))
}

/// Any other `text`, which is escaped, so that it is ASCII and breaks no row.
fn quote(label: &str, text: &str) -> String {
    show(label, json_string(text))
}

fn quote_or_none(label: &str, text: Option<&str>) -> String {
    text.map_or_else(
        || format!("{label}: GitHub names none"),
        |text| quote(label, text),
    )
}
