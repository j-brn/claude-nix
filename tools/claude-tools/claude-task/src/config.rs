//! The configuration file of the tools and timeouts a task uses.

use std::fs;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Config {
    pub(crate) claude: String,
    pub(crate) tmux: PathBuf,
    pub(crate) tmux_conf: String,
    pub(crate) child_tmux_conf: PathBuf,
    pub(crate) prompt_mode: String,
    pub(crate) systemctl: PathBuf,
    pub(crate) systemd_cat: PathBuf,
    pub(crate) zenity: PathBuf,
    pub(crate) task_launch_bin: PathBuf,
    pub(crate) projects_dir: PathBuf,
    pub(crate) prompt_timeout: NonZeroU32,
    pub(crate) start_timeout: NonZeroU32,
    #[serde(default = "launcher_timeout")]
    pub(crate) launcher_timeout: NonZeroU32,
}

fn launcher_timeout() -> NonZeroU32 {
    NonZeroU32::new(5).expect("5 is not zero")
}

impl Config {
    pub(crate) fn load(path: &Path) -> Result<Self, String> {
        let at = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        let text = fs::read(path).map_err(|e| at(&e))?;

        serde_json::from_slice(&text).map_err(|e| at(&e))
    }
}
