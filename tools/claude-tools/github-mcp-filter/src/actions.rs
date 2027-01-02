//! The writes: their tools, and what each of them may be asked to do.

use std::collections::BTreeMap;
use std::fmt;
use std::num::NonZeroU64;

use serde::Deserialize;
use serde_json::{Map, Value, json};

mod ready;

pub(crate) use ready::Tip;

use crate::policy::typed;
use crate::protocol::strict;
use crate::repository::{GitRef, Repository, WorkflowFile};

const MAX_TITLE: usize = 256;
const MAX_MESSAGE: usize = 8 << 10;
const MAX_INPUTS: usize = 25;
const ENTRY_FORMS: &str = "an entry is `merge OWNER/REPO#N METHOD` or `run-workflow OWNER/REPO \
    FILE REF [INPUTS as a JSON object of strings]`";

/// The entries of the write tools in the list the session gets.
pub(crate) fn tools() -> [Value; 4] {
    let run_id = json!({"type": "integer", "minimum": 1, "description": "Workflow run ID"});

    [
        tool(
            "merge_pull_request",
            "Merges an open pull request after the user has approved it on the host.",
            json!({
                "pull_number": {
                    "type": "integer", "minimum": 1, "description": "Pull request number",
                },
                "merge_method": {"type": "string", "enum": ["merge", "squash", "rebase"]},
                "commit_title": {
                    "type": "string",
                    "maxLength": MAX_TITLE,
                    "description": "One line; not for rebase. GitHub writes it by default",
                },
                "commit_message": {
                    "type": "string",
                    "description": "At most 8 KiB; not for rebase. GitHub writes it by default",
                },
            }),
            &["pull_number", "merge_method"],
        ),
        tool(
            "run_workflow",
            "Starts a GitHub Actions workflow on a branch or tag after the user has approved it \
             on the host, and returns the ID of the run.",
            json!({
                "workflow": {"type": "string", "description": "File name, such as ci.yml"},
                "ref": {"type": "string", "description": "Branch or tag"},
                "inputs": {
                    "type": "object",
                    "additionalProperties": {"type": "string"},
                    "maxProperties": MAX_INPUTS,
                },
            }),
            &["workflow", "ref"],
        ),
        tool(
            "rerun_workflow_run",
            "Runs a completed GitHub Actions run again after the user has approved it on the host.",
            json!({
                "run_id": run_id,
                "failed_jobs_only": {"type": "boolean", "default": false},
            }),
            &["run_id"],
        ),
        tool(
            "cancel_workflow_run",
            "Cancels a GitHub Actions run after the user has approved it on the host.",
            json!({"run_id": run_id}),
            &["run_id"],
        ),
    ]
}

/// Whether `name` is a write tool.
pub(crate) fn is_tool(name: &str) -> bool {
    tools().iter().any(|tool| tool["name"] == name)
}

fn tool(name: &str, description: &str, mut properties: Value, required: &[&str]) -> Value {
    properties["owner"] = json!({"type": "string", "description": "Repository owner"});
    properties["repo"] = json!({"type": "string", "description": "Repository name"});

    let required = [&["owner", "repo"], required].concat();

    json!({
        "name": name,
        "description": description,
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false,
        },
        "annotations": {"readOnlyHint": false, "destructiveHint": true},
    })
}

/// A write that the session asks for.
#[derive(Debug, PartialEq)]
pub(crate) struct Action {
    repository: Repository,
    kind: Kind,
}

/// The variant is the tool, its fields are the tool's arguments.
#[derive(Debug, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Kind {
    MergePullRequest(Merge),
    RunWorkflow(Dispatch),
    RerunWorkflowRun(Rerun),
    CancelWorkflowRun(Cancel),
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Merge {
    pull_number: NonZeroU64,
    merge_method: MergeMethod,
    commit_title: Option<String>,
    commit_message: Option<String>,
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Dispatch {
    workflow: WorkflowFile,
    #[serde(rename = "ref")]
    git_ref: GitRef,
    #[serde(default)]
    inputs: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Rerun {
    run_id: NonZeroU64,
    #[serde(default)]
    failed_jobs_only: bool,
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Cancel {
    run_id: NonZeroU64,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(try_from = "String")]
enum MergeMethod {
    Merge,
    Squash,
    Rebase,
}

impl TryFrom<String> for MergeMethod {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        match text.as_str() {
            "merge" => Ok(Self::Merge),
            "squash" => Ok(Self::Squash),
            "rebase" => Ok(Self::Rebase),
            _ => Err("the merge method must be merge, squash or rebase"),
        }
    }
}

impl fmt::Display for MergeMethod {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::Merge => "merge",
            Self::Squash => "squash",
            Self::Rebase => "rebase",
        })
    }
}

impl Merge {
    fn check(&self) -> Result<(), String> {
        let is_line = |title: &str| {
            (1..=MAX_TITLE).contains(&title.chars().count())
                && !title.contains(|c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
        };

        if self.merge_method == MergeMethod::Rebase
            && (self.commit_title.is_some() || self.commit_message.is_some())
        {
            return Err("a rebase keeps the messages of its commits, so it takes none".into());
        }

        if !self.commit_title.as_deref().is_none_or(is_line) {
            return Err(format!(
                "commit_title must be one line of 1 to {MAX_TITLE} characters"
            ));
        }

        if self
            .commit_message
            .as_ref()
            .is_some_and(|message| message.len() > MAX_MESSAGE)
        {
            return Err("commit_message may have at most 8 KiB".into());
        }

        Ok(())
    }
}

impl Action {
    /// The write that the write tool `tool` does with `arguments`.
    pub(crate) fn from_arguments(
        tool: &str,
        mut arguments: Map<String, Value>,
    ) -> Result<Self, String> {
        let repository = Repository::take(&mut arguments)?;
        let arguments: Value = typed(arguments)?;
        let kind = typed(Map::from_iter([(tool.into(), arguments)]))?;

        Self::new(repository, kind)
    }

    /// The write that an entry of an approval ahead names.
    pub(crate) fn from_entry(entry: &str) -> Result<Self, String> {
        let words: Vec<&str> = entry.splitn(5, ' ').collect();

        match words[..] {
            ["merge", pull, method] => {
                let (repository, number) = pull.split_once('#').ok_or(ENTRY_FORMS)?;
                let repository: Repository = repository.parse()?;
                let pull_number: NonZeroU64 = number.parse().map_err(|_| ENTRY_FORMS)?;
                let merge_method: MergeMethod = method.to_owned().try_into()?;
                let merge = Merge {
                    pull_number,
                    merge_method,
                    commit_title: None,
                    commit_message: None,
                };

                Self::new(repository, Kind::MergePullRequest(merge))
            }
            [
                "run-workflow",
                repository,
                workflow,
                git_ref,
                ref inputs @ ..,
            ] => {
                let repository: Repository = repository.parse()?;
                let workflow: WorkflowFile = workflow.to_owned().try_into()?;
                let git_ref: GitRef = git_ref.to_owned().try_into()?;
                let inputs = match inputs.first() {
                    None => BTreeMap::new(),
                    Some(inputs) => strict(inputs.as_bytes())
                        .and_then(serde_json::from_value)
                        .map_err(|e| format!("the inputs are no JSON object of strings: {e}"))?,
                };
                let dispatch = Dispatch {
                    workflow,
                    git_ref,
                    inputs,
                };

                Self::new(repository, Kind::RunWorkflow(dispatch))
            }
            _ => Err(ENTRY_FORMS.into()),
        }
    }

    fn new(repository: Repository, kind: Kind) -> Result<Self, String> {
        match &kind {
            Kind::MergePullRequest(merge) => merge.check()?,
            Kind::RunWorkflow(dispatch) if dispatch.inputs.len() > MAX_INPUTS => {
                return Err(format!("a workflow takes at most {MAX_INPUTS} inputs"));
            }
            Kind::RunWorkflow(_) | Kind::RerunWorkflowRun(_) | Kind::CancelWorkflowRun(_) => {}
        }

        Ok(Self { repository, kind })
    }

    pub(crate) fn is_merge(&self) -> bool {
        matches!(self.kind, Kind::MergePullRequest(_))
    }

    /// What the session asks to do.
    pub(crate) fn purpose(&self) -> &'static str {
        match &self.kind {
            Kind::MergePullRequest(_) => "merge a pull request",
            Kind::RunWorkflow(_) => "run a workflow",
            Kind::RerunWorkflowRun(rerun) if rerun.failed_jobs_only => {
                "rerun the failed jobs of a workflow run"
            }
            Kind::RerunWorkflowRun(_) => "rerun all jobs of a workflow run",
            Kind::CancelWorkflowRun(_) => "cancel a workflow run",
        }
    }
}

// For the journal: only text of checked characters, and how much there is of the other.
impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let repository = &self.repository;

        match &self.kind {
            Kind::MergePullRequest(merge) => {
                write!(
                    f,
                    "merge {repository}#{} {}",
                    merge.pull_number, merge.merge_method
                )?;

                for (name, text) in [
                    ("title", &merge.commit_title),
                    ("message", &merge.commit_message),
                ] {
                    if let Some(text) = text {
                        write!(f, " {name}={} bytes", text.len())?;
                    }
                }

                Ok(())
            }
            Kind::RunWorkflow(Dispatch {
                workflow,
                git_ref,
                inputs,
            }) => write!(
                f,
                "run-workflow {repository} {workflow} {git_ref} inputs={}",
                inputs.len()
            ),
            Kind::RerunWorkflowRun(Rerun {
                run_id,
                failed_jobs_only,
            }) => write!(
                f,
                "rerun {repository} {run_id} failed-jobs-only={failed_jobs_only}"
            ),
            Kind::CancelWorkflowRun(Cancel { run_id }) => {
                write!(f, "cancel {repository} {run_id}")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refusal(tool: &str, mut arguments: Value, key: &str, value: Value) -> Option<String> {
        arguments[key] = value;

        Action::from_arguments(tool, arguments.as_object().unwrap().clone()).err()
    }

    #[test]
    fn arguments_outside_the_schema_are_refused() {
        let merge = json!({"owner": "o", "repo": "r", "pull_number": 1, "merge_method": "merge"});
        let dispatch = json!({"owner": "o", "repo": "r", "workflow": "ci.yml", "ref": "a/b"});
        let run = json!({"owner": "o", "repo": "r", "run_id": 1});
        let inputs: BTreeMap<String, &str> = (0..26).map(|i| (i.to_string(), "")).collect();

        for (tool, arguments, wrong) in [
            (
                "merge_pull_request",
                &merge,
                vec![
                    ("pull_number", json!("1")),
                    ("pull_number", json!(0)),
                    ("pull_number", json!(1.0)),
                    ("merge_method", json!("Merge")),
                    ("merge_method", json!(1)),
                    ("merge_method", json!({"merge": null})),
                    ("commit_title", json!("")),
                    ("commit_title", json!("a\nb")),
                    ("commit_title", json!("a\u{2028}b")),
                    ("commit_title", json!("é".repeat(257))),
                    ("commit_title", json!(["a"])),
                    ("commit_message", json!("é".repeat(4097))),
                    ("commit_message", json!(null)),
                    ("sha", json!("a")),
                ],
            ),
            (
                "run_workflow",
                &dispatch,
                vec![
                    ("workflow", json!(1)),
                    ("workflow", json!("../ci.yml")),
                    ("ref", json!("a/../b")),
                    ("ref", json!("a/statuses")),
                    ("ref", json!(["main"])),
                    ("inputs", json!({"a": 1})),
                    ("inputs", json!({"a": null})),
                    ("inputs", json!([])),
                    ("inputs", json!("{}")),
                    ("inputs", json!(inputs)),
                    ("git_ref", json!("main")),
                ],
            ),
            (
                "rerun_workflow_run",
                &run,
                vec![
                    ("run_id", json!(-1)),
                    ("failed_jobs_only", json!("true")),
                    ("failed_jobs_only", json!(null)),
                    ("enable_debug_logging", json!(true)),
                ],
            ),
            (
                "cancel_workflow_run",
                &run,
                vec![
                    ("run_id", json!("1")),
                    ("run_id", json!([1])),
                    ("failed_jobs_only", json!(true)),
                ],
            ),
        ] {
            assert_eq!(refusal(tool, arguments.clone(), "owner", json!("o")), None);

            for (key, value) in wrong.into_iter().chain([
                ("owner", json!("o/p")),
                ("repo", json!("..")),
                ("repo", json!(1)),
                ("_x", json!(1)),
            ]) {
                let refused = refusal(tool, arguments.clone(), key, value.clone());

                assert!(refused.is_some(), "{tool} {key}: {value}");
            }
        }
    }

    #[test]
    fn a_rebase_takes_no_message() {
        let rebase = json!({"owner": "o", "repo": "r", "pull_number": 1, "merge_method": "rebase"});

        for key in ["commit_title", "commit_message"] {
            let refused = refusal("merge_pull_request", rebase.clone(), key, json!("a"));

            assert!(refused.unwrap().contains("rebase"), "{key}");
        }
    }
}
