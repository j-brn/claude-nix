//! What the service holds: the machines' tokens, their days and their limits.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

use anyhow::Result;
use axum::body::Bytes;
use tokio::sync::Mutex;
use tokio::task;
use usage_format::{DayFile, DayName, Int53, Machine, MachineIndex, utc_date};

use crate::days::Days;
use crate::limits::Limits;
use crate::metrics::Usage;
use crate::tokens::Tokens;

const METRICS_MAX_AGE: Duration = Duration::from_secs(60);

/// The state behind both listeners.
pub struct Hub {
    pub tokens: Tokens,
    pub days: Days,
    pub limits: Limits,
    metrics: Mutex<Option<(Instant, Bytes)>>,
}

impl Hub {
    /// Loads what the machines of `tokens` have stored in `state_dir`.
    pub fn open(state_dir: &Path, tokens: Tokens) -> Result<Self> {
        let days = Days::open(state_dir, tokens.machines())?;
        let limits = Limits::open(state_dir.join("limits"), |machine| {
            tokens.machines().any(|known| known == machine)
        })?;

        Ok(Self {
            tokens,
            days,
            limits,
            metrics: Mutex::new(None),
        })
    }

    /// The days of every machine that has stored days or limits, and its last push of either.
    pub fn index(&self) -> BTreeMap<Machine, MachineIndex> {
        let mut index = self.days.index();

        for (machine, received) in self.limits.received() {
            let stored = index.entry(machine).or_insert(MachineIndex {
                last_push: received,
                days: BTreeMap::new(),
            });

            stored.last_push = stored.last_push.max(received);
        }

        index
    }

    /// The text of the metrics, computed again once it is a minute old.
    pub async fn metrics(&'static self) -> Bytes {
        let mut cached = self.metrics.lock().await;

        if let Some((computed, text)) = &*cached
            && computed.elapsed() < METRICS_MAX_AGE
        {
            return text.clone();
        }

        // The guard moves into the work, which goes on when the caller is gone.
        task::spawn_blocking(move || {
            let text = Bytes::from(self.compute_metrics(SystemTime::now().into()));

            *cached = Some((Instant::now(), text.clone()));

            text
        })
        .await
        .expect("computing metrics never panics")
    }

    fn compute_metrics(&self, now: Int53) -> String {
        let index = self.index();
        let mut usage = Usage::new(utc_date(now));
        let mut last_push = BTreeMap::new();

        for (machine, stored) in index {
            for day in stored.days.into_keys() {
                if !usage.covers(day) {
                    continue;
                }

                match self.day_file(&machine, day) {
                    Ok(Some(file)) => usage.add(&machine, day, &file),
                    Ok(None) => {}
                    Err(e) => eprintln!("claude-usage-hub: left {machine} {day} out: {e:#}"),
                }
            }

            last_push.insert(machine, stored.last_push);
        }

        usage.text(&self.limits.current(now), &last_push)
    }

    fn day_file(&self, machine: &Machine, day: DayName) -> Result<Option<DayFile>> {
        let bytes = self.days.read(machine, day)?;

        Ok(bytes.map(|bytes| DayFile::parse(&bytes)).transpose()?)
    }
}
