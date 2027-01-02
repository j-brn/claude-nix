//! The outcome of the last sync, which the sync writes and the table shows.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::Path;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use usage_format::{DayName, Int53, Invalid, Machine};

use crate::files::{self, if_exists};

/// How a sync ended.
#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SyncState {
    /// The service answered every request, though it can have refused a day.
    Ok,
    /// The service gave no answer or a broken one.
    Unreachable,
    /// The service does not know the token.
    Refused,
    /// The token's file is missing, unreadable or malformed.
    #[default]
    NoToken,
}

impl fmt::Display for SyncState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Ok => "ok",
            Self::Unreachable => "the service is unreachable",
            Self::Refused => "the service refused the token",
            Self::NoToken => "no usable token file",
        })
    }
}

/// The outcome of the last sync, with what is still true from those before it.
#[derive(Default, Serialize, Deserialize)]
pub struct SyncRecord {
    /// When the last sync started, in seconds since the epoch.
    pub attempted_at: Int53,
    /// When the last sync that ended well, also with every local file, started.
    pub succeeded_at: Option<Int53>,
    /// How the last sync ended.
    pub state: SyncState,
    /// The days of this machine that the service did not take.
    pub refused_days: BTreeSet<DayName>,
    /// The task days of this machine that the service did not take.
    #[serde(default)]
    pub refused_task_days: BTreeSet<DayName>,
    /// When each machine last stored something, as the service last said.
    pub last_push: BTreeMap<Machine, Int53>,
}

impl SyncRecord {
    /// Reads the record, `None` before the first sync.
    pub fn read(path: &Path) -> Result<Option<Self>> {
        let json = if_exists(fs::read(path))?;

        Ok(json
            .map(|json| serde_json::from_slice(&json).map_err(Invalid::from))
            .transpose()?)
    }

    /// Replaces the record at `path`.
    pub fn write(&self, path: &Path) -> Result<()> {
        Ok(files::replace(path, &serde_json::to_vec(self)?, None)?)
    }
}
