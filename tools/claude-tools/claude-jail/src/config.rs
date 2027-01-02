//! The JSON config the home-manager module generates, and the modes a launch picks from it and
//! its environment.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

use anyhow::Context;
use host_service::{LD_COPY_PREFIX, task, without_ld};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::exit::fatal;
use crate::held::is_socket;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Config {
    pub(crate) systemctl: String,
    pub(crate) systemd_run: String,
    pub(crate) systemd_cat: String,
    pub(crate) setsid: String,
    pub(crate) resolve_dir: String,
    pub(crate) ssh_config: String,
    pub(crate) known_hosts: String,
    pub(crate) claude: String,
    pub(crate) wait_for_route: String,
    pub(crate) host_run_bin: String,
    pub(crate) python_bin: String,
    pub(crate) zenity: String,
    pub(crate) tmux: String,
    pub(crate) tmux_conf: String,
    pub(crate) bash: String,
    pub(crate) vim: String,
    pub(crate) ssh_filter: String,
    pub(crate) host_exec: String,
    pub(crate) github_mcp: Option<String>,
    pub(crate) ssh_agent_mode: String,
    pub(crate) ssh_agent_unlock: Option<String>,
    pub(crate) unlock_phrase_file: Option<String>,
    pub(crate) ssh_fetch_mode: String,
    pub(crate) ssh: String,
    pub(crate) git_ssh: String,
    pub(crate) https_fetch: HttpsFetch,
    pub(crate) host_exec_mode: String,
    pub(crate) prompt_mode: String,
    pub(crate) prompt_timeout: NonZeroU32,
    #[serde(default = "helper_timeout")]
    pub(crate) helper_timeout: NonZeroU32,
    pub(crate) gateway_port: u16,
    pub(crate) gateway_default: bool,
    pub(crate) gateway_report: bool,
    pub(crate) gh: bool,
    pub(crate) env: BTreeMap<String, String>,
    pub(crate) pass_env: Vec<String>,
    pub(crate) extra_bind_paths: Vec<String>,
    pub(crate) projects_dir: Option<PathBuf>,
    pub(crate) allowed_mcp_servers: BTreeMap<String, Vec<Value>>,
    pub(crate) presets: BTreeMap<String, Preset>,
}

fn helper_timeout() -> NonZeroU32 {
    NonZeroU32::new(5).expect("5 is not zero")
}

#[derive(Deserialize)]
pub(crate) struct Preset {
    pub(crate) env: BTreeMap<String, String>,
    pub(crate) gateway: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HttpsFetch {
    pub(crate) always: Vec<GitConfig>,
    pub(crate) without_relay: Vec<GitConfig>,
}

#[derive(Deserialize)]
pub(crate) struct GitConfig {
    pub(crate) key: String,
    pub(crate) value: String,
}

impl Config {
    pub(crate) fn systemctl(&self, args: &[&str]) -> bool {
        without_ld(&mut Command::new(&self.systemctl))
            .args(args)
            .status()
            .is_ok_and(|status| status.success())
    }

    pub(crate) fn passed_env(&self) -> Vec<(String, OsString)> {
        self.pass_env
            .iter()
            .map(|name| {
                let value = if name.starts_with("LD_") {
                    env::var_os(format!("{LD_COPY_PREFIX}{name}"))
                } else {
                    env::var_os(name)
                };

                (name.clone(), value.unwrap_or_default())
            })
            .collect()
    }
}

pub(crate) fn load<T: DeserializeOwned>(path: &Path) -> anyhow::Result<T> {
    let text = fs::read(path).with_context(|| path.display().to_string())?;

    serde_json::from_slice(&text).with_context(|| path.display().to_string())
}

pub(crate) fn task_role() -> String {
    let role = setting(task::ENV_ROLE, "");

    if !matches!(role.as_str(), "meta" | "child" | "") {
        fatal("CLAUDE_TASK_ROLE must be meta, child or unset.");
    }

    role
}

pub(crate) fn ssh_mode(config: &Config, role: &str, warn: bool) -> (String, OsString) {
    let mut ssh_mode = setting(task::ENV_SSH_AGENT, &config.ssh_agent_mode);

    if !matches!(ssh_mode.as_str(), "confirm" | "auto" | "off") {
        fatal("CLAUDE_SSH_AGENT or sshAgentMode must be confirm, auto or off.");
    }

    // A child session works unattended, so its signing prompts could go unanswered.
    if role == "child" && ssh_mode == "confirm" {
        ssh_mode = "auto".into();
    }

    let upstream = env::var_os("SSH_AUTH_SOCK").unwrap_or_default();

    if ssh_mode != "off" && !is_socket(Path::new(&upstream)) {
        if warn {
            println!("Warning: SSH_AUTH_SOCK is not a socket; the jail gets no SSH agent.");
        }

        ssh_mode = "off".into();
    }

    (ssh_mode, upstream)
}

pub(crate) fn fetch_mode(config: &Config) -> String {
    let fetch = setting(task::ENV_SSH_FETCH, &config.ssh_fetch_mode);

    if !matches!(fetch.as_str(), "prompt" | "relay") {
        fatal("CLAUDE_SSH_FETCH or sshFetchMode must be prompt or relay.");
    }

    fetch
}

pub(crate) fn host_exec_mode(config: &Config) -> String {
    let host_exec = setting(task::ENV_HOST_EXEC, &config.host_exec_mode);

    if !matches!(host_exec.as_str(), "on" | "off") {
        fatal("CLAUDE_HOST_EXEC or hostExecMode must be on or off.");
    }

    host_exec
}

pub(crate) fn prompt_mode(config: &Config) -> String {
    host_service::prompt_mode(&config.prompt_mode).unwrap_or_else(|| {
        fatal("CLAUDE_PROMPT or promptMode must be terminal or dialog.");
    })
}

pub(crate) fn setting(name: &str, default: &str) -> String {
    env::var_os(name)
        .filter(|value| !value.is_empty())
        .map_or(default.into(), |value| value.to_string_lossy().into_owned())
}
