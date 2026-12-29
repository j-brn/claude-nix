//! The launch record a child session's tmux session starts from, and the
//! environment and arguments the meta orchestrator and a child session get.

use std::collections::BTreeMap;
use std::env;
use std::fs::{File, OpenOptions};
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::process::Command;

use host_service::{json_string, task};
use nix::fcntl::OFlag;
use nix::unistd::getuid;
use serde::{Deserialize, Serialize};

use crate::request::{check_task, repo_path, with_line};

const MAX_RECORD: u64 = 64 * 1024;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Record {
    pub(crate) task: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) name: Option<String>,
    pub(crate) slug: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) line: Option<String>,
    pub(crate) repository: String,
    pub(crate) brief: String,
    pub(crate) claude: String,
    pub(crate) environment: BTreeMap<String, String>,
}

impl Record {
    /// Reads the record at `path`, a private file of this user, and checks its names.
    pub(crate) fn read(path: &Path) -> Result<Self, String> {
        let at = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(OFlag::O_NOFOLLOW.bits())
            .open(path)
            .map_err(|e| at(&e))?;
        let meta = file.metadata().map_err(|e| at(&e))?;

        if !meta.is_file() || meta.uid() != getuid().as_raw() || meta.mode() & 0o077 != 0 {
            return Err(at(&"not a private file of this user"));
        }

        let mut text = Vec::new();

        file.take(MAX_RECORD + 1)
            .read_to_end(&mut text)
            .map_err(|e| at(&e))?;

        if text.len() as u64 > MAX_RECORD {
            return Err(at(&"too large"));
        }

        let record: Self = serde_json::from_slice(&text).map_err(|e| at(&e))?;

        check_task(&record.task)?;

        if let Some(name) = record
            .name
            .as_deref()
            .filter(|name| !task::is_given_name(name.as_bytes()))
        {
            return Err(format!("invalid name {}", json_string(name)));
        }

        if !task::is_slug(record.slug.as_bytes()) {
            return Err(format!("invalid slug {}", json_string(&record.slug)));
        }

        if let Some(line) = record
            .line
            .as_deref()
            .filter(|line| !task::is_line(line.as_bytes()))
        {
            return Err(format!("invalid line {}", json_string(line)));
        }

        Ok(record)
    }

    pub(crate) fn session(&self) -> String {
        with_line(&self.slug, self.line.as_deref())
    }

    /// Opens the repository, which has to be a directory of this user at its real path.
    pub(crate) fn open_repository(&self) -> Result<File, String> {
        let invalid = || format!("invalid repository {}", json_string(&self.repository));

        if !repo_path(&self.repository) {
            return Err(invalid());
        }

        let (repo, real) =
            host_service::open_held(Path::new(&self.repository)).map_err(|_| invalid())?;

        if real != Path::new(&self.repository)
            || !repo
                .metadata()
                .is_ok_and(|meta| meta.is_dir() && meta.uid() == getuid().as_raw())
        {
            return Err(invalid());
        }

        Ok(repo)
    }
}

/// Removes every inherited `CLAUDE_TASK_*`, `CLAUDE_BIND_*` and `CLAUDE_HANDOFF_*`
/// variable from what `command` passes on.
pub(crate) fn remove_task_environment(command: &mut Command) -> &mut Command {
    for (name, _) in env::vars_os() {
        if task::PREFIXES
            .iter()
            .any(|prefix| name.as_encoded_bytes().starts_with(prefix.as_bytes()))
        {
            command.env_remove(name);
        }
    }

    command
}

/// The environment of the meta orchestrator of the task directory `task_dir`; `projects` is the
/// canonical projects directory, which a discovery task may read.
pub(crate) fn meta_environment(
    task_dir: &str,
    repos: &[&str],
    handoff: Option<&str>,
    projects: Option<&str>,
) -> BTreeMap<String, String> {
    let out = format!("{task_dir}.out");
    let read_only = repos
        .iter()
        .copied()
        .chain([out.as_str()])
        .collect::<Vec<_>>()
        .join(":");

    [
        (task::ENV_ROLE, "meta".into()),
        (task::ENV_DIR, task_dir.into()),
        (task::ENV_SOCK, format!("{task_dir}.sock")),
        (task::ENV_ADD_DIRS, read_only.clone()),
        (task::ENV_HANDOFF_DIR, format!("{task_dir}/handoffs")),
        (task::ENV_BIND_RO, read_only),
        (task::ENV_BIND_RW, format!("{task_dir}.sock")),
    ]
    .into_iter()
    .chain(handoff.map(|file| (task::ENV_HANDOFF_FILE, file.into())))
    .chain(projects.map(|dir| (task::ENV_PROJECTS, dir.into())))
    .map(|(name, value)| (name.into(), value))
    .collect()
}

/// The goal a child session works towards, fixed by the launcher.
pub(crate) fn goal(brief: &str, out: &str, inbox: &str) -> String {
    format!(
        "/goal every work package in {brief} is committed and reviewed with passing checks or \
         listed as parked in {out}/status.md, every decision in {out} has an answer in {inbox}, \
         and {out}/report.md is written; or {inbox}/stop.md exists"
    )
}

/// The settings a child session takes over from the meta orchestrator, as this launcher
/// inherited them on the host; an empty one stands for the jail launcher's default.
pub(crate) struct Inherited {
    ssh_agent: String,
    ssh_fetch: String,
    review: String,
    gpu: String,
    gateway: String,
    preset: String,
}

impl Inherited {
    pub(crate) fn from_env() -> Self {
        let setting = |name| env::var(name).unwrap_or_default();

        Self {
            ssh_agent: setting(task::ENV_SSH_AGENT),
            ssh_fetch: setting(task::ENV_SSH_FETCH),
            review: setting(task::ENV_REVIEW),
            gpu: setting(task::ENV_GPU),
            gateway: setting(task::ENV_GATEWAY),
            preset: setting(task::ENV_PRESET),
        }
    }

    /// Whether the child sessions get the GPU.
    pub(crate) fn has_gpu(&self) -> bool {
        self.gpu == "1"
    }

    /// The preset of a child session whose launch entry asks for `requested`.
    pub(crate) fn preset<'a>(&'a self, requested: Option<&'a str>) -> &'a str {
        [requested.unwrap_or_default(), &self.preset]
            .into_iter()
            .find(|preset| !preset.is_empty())
            .unwrap_or(task::DEFAULT_PRESET)
    }
}

/// The environment of the child session in `repo`, which stays out of the read-only binds, since
/// the jail refuses a bind list that repeats a path or names its own root. `requested` is the
/// preset its launch entry asks for.
pub(crate) fn environment(
    task_dir: &str,
    out_dir: &str,
    brief: &str,
    repo: &str,
    named: &[&str],
    inherited: &Inherited,
    requested: Option<&str>,
) -> BTreeMap<String, String> {
    let read_only: Vec<&str> = named
        .iter()
        .copied()
        .filter(|other| *other != repo)
        .chain([task_dir])
        .collect();

    [
        // Set even when empty: the task's tmux server, which an earlier launcher may have
        // started, would otherwise hand on that launcher's value.
        (task::ENV_SSH_AGENT, inherited.ssh_agent.clone()),
        (task::ENV_SSH_FETCH, inherited.ssh_fetch.clone()),
        (task::ENV_REVIEW, inherited.review.clone()),
        (task::ENV_GPU, inherited.gpu.clone()),
        (task::ENV_GATEWAY, inherited.gateway.clone()),
        (task::ENV_PRESET, inherited.preset(requested).into()),
        (task::ENV_HOST_EXEC, "off".into()),
        (task::ENV_ROLE, "child".into()),
        (task::ENV_DIR, task_dir.into()),
        (task::ENV_OUT, out_dir.into()),
        (task::ENV_ADD_DIRS, format!("{task_dir}:{out_dir}")),
        (task::ENV_HANDOFF_DIR, format!("{out_dir}/handoffs")),
        (task::ENV_HANDOFF_FILE, brief.into()),
        (task::ENV_BIND_RO, read_only.join(":")),
        (task::ENV_BIND_RW, out_dir.into()),
    ]
    .into_iter()
    .map(|(name, value)| (name.into(), value))
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inherited(value: &str) -> Inherited {
        Inherited {
            ssh_agent: value.into(),
            ssh_fetch: value.into(),
            review: value.into(),
            gpu: value.into(),
            gateway: value.into(),
            preset: value.into(),
        }
    }

    #[test]
    fn environment_binds_the_other_repositories_and_the_task() {
        let env = environment(
            "/s/t",
            "/s/t.out/b",
            "/s/t/repos/b/brief-1.md",
            "/c/b",
            &["/c/a", "/c/b", "/c/c"],
            &Inherited {
                ssh_agent: "confirm".into(),
                ssh_fetch: "prompt".into(),
                review: "local".into(),
                gpu: "1".into(),
                gateway: "1".into(),
                preset: "hetzner".into(),
            },
            None,
        );
        let expected: BTreeMap<String, String> = [
            ("CLAUDE_SSH_AGENT", "confirm"),
            ("CLAUDE_SSH_FETCH", "prompt"),
            ("CLAUDE_REVIEW", "local"),
            ("CLAUDE_GPU", "1"),
            ("CLAUDE_GATEWAY", "1"),
            ("CLAUDE_PRESET", "hetzner"),
            ("CLAUDE_HOST_EXEC", "off"),
            ("CLAUDE_TASK_ROLE", "child"),
            ("CLAUDE_TASK_DIR", "/s/t"),
            ("CLAUDE_TASK_OUT", "/s/t.out/b"),
            ("CLAUDE_TASK_ADD_DIRS", "/s/t:/s/t.out/b"),
            ("CLAUDE_HANDOFF_DIR", "/s/t.out/b/handoffs"),
            ("CLAUDE_HANDOFF_FILE", "/s/t/repos/b/brief-1.md"),
            ("CLAUDE_BIND_RO", "/c/a:/c/c:/s/t"),
            ("CLAUDE_BIND_RW", "/s/t.out/b"),
        ]
        .into_iter()
        .map(|(k, v)| (k.into(), v.into()))
        .collect();

        assert_eq!(env, expected);
    }

    #[test]
    fn a_single_repository_binds_only_the_task() {
        let env = environment(
            "/s/t",
            "/s/t.out/a",
            "/s/t/repos/a/b.md",
            "/c/a",
            &["/c/a"],
            &inherited(""),
            None,
        );

        assert_eq!(env["CLAUDE_BIND_RO"], "/s/t");
    }

    #[test]
    fn an_empty_inherited_setting_is_set_too() {
        let env = environment(
            "/s/t",
            "/s/t.out/a",
            "/s/t/b.md",
            "/c/a",
            &["/c/a"],
            &inherited(""),
            None,
        );

        for name in [
            "CLAUDE_SSH_AGENT",
            "CLAUDE_SSH_FETCH",
            "CLAUDE_REVIEW",
            "CLAUDE_GPU",
            "CLAUDE_GATEWAY",
        ] {
            assert_eq!(env[name], "", "{name}");
        }
    }

    #[test]
    fn meta_environment_binds_the_repositories_and_the_out_directories() {
        let env = meta_environment(
            "/s/t",
            &["/c/a", "/c/b"],
            Some("/h/.claude/handoffs/meta/x.md"),
            None,
        );
        let expected: BTreeMap<String, String> = [
            ("CLAUDE_TASK_ROLE", "meta"),
            ("CLAUDE_TASK_DIR", "/s/t"),
            ("CLAUDE_TASK_SOCK", "/s/t.sock"),
            ("CLAUDE_TASK_ADD_DIRS", "/c/a:/c/b:/s/t.out"),
            ("CLAUDE_HANDOFF_DIR", "/s/t/handoffs"),
            ("CLAUDE_BIND_RO", "/c/a:/c/b:/s/t.out"),
            ("CLAUDE_BIND_RW", "/s/t.sock"),
            ("CLAUDE_HANDOFF_FILE", "/h/.claude/handoffs/meta/x.md"),
        ]
        .into_iter()
        .map(|(k, v)| (k.into(), v.into()))
        .collect();

        assert_eq!(env, expected);
        assert!(
            !meta_environment("/s/t", &["/c/a"], None, None).contains_key("CLAUDE_HANDOFF_FILE")
        );
    }

    #[test]
    fn a_discovery_task_reads_the_projects_directory_and_the_out_directories() {
        let env = meta_environment("/s/t", &[], None, Some("/c"));

        assert_eq!(env["CLAUDE_TASK_PROJECTS"], "/c");
        assert_eq!(env["CLAUDE_BIND_RO"], "/s/t.out");
        assert_eq!(env["CLAUDE_TASK_ADD_DIRS"], "/s/t.out");
    }

    #[test]
    fn the_jail_takes_every_variable() {
        let launcher = [
            "CLAUDE_BIND_RO",
            "CLAUDE_BIND_RW",
            "CLAUDE_SSH_AGENT",
            "CLAUDE_SSH_FETCH",
            "CLAUDE_REVIEW",
            "CLAUDE_GPU",
            "CLAUDE_GATEWAY",
            "CLAUDE_PRESET",
            "CLAUDE_HOST_EXEC",
        ];
        let meta = meta_environment("/s/t", &["/c/a"], Some("/h/x.md"), Some("/c"));
        let child = environment(
            "/s/t",
            "/s/t.out/a",
            "/s/t/b.md",
            "/c/a",
            &["/c/a"],
            &inherited(""),
            None,
        );

        for name in meta.keys().chain(child.keys()).map(String::as_str) {
            assert!(
                task::ENV.contains(&name) || launcher.contains(&name),
                "{name}"
            );
        }
    }

    #[test]
    fn a_child_gets_its_own_preset_before_the_inherited_and_the_default_one() {
        for (requested, own, expected) in [
            (Some("glm"), "hetzner", "glm"),
            (Some("glm"), "", "glm"),
            (None, "hetzner", "hetzner"),
            (None, "", "anthropic"),
        ] {
            let inherited = inherited(own);
            let env = environment(
                "/s/t",
                "/s/t.out/a",
                "/s/t/b.md",
                "/c/a",
                &["/c/a"],
                &inherited,
                requested,
            );

            assert_eq!(inherited.preset(requested), expected);
            assert_eq!(env["CLAUDE_PRESET"], expected);
        }
    }

    #[test]
    fn goal_names_the_brief_and_both_channels() {
        assert_eq!(
            goal("/s/t/repos/a/brief-1.md", "/s/t.out/a", "/s/t/repos/a/in"),
            "/goal every work package in /s/t/repos/a/brief-1.md is committed and reviewed with \
             passing checks or listed as parked in /s/t.out/a/status.md, every decision in \
             /s/t.out/a has an answer in /s/t/repos/a/in, and /s/t.out/a/report.md is written; \
             or /s/t/repos/a/in/stop.md exists"
        );
    }
}
