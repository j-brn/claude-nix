//! The stored days of every machine.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::SystemTime;

use anyhow::Result;
use usage_format::{DayFile, DayName, Machine, MachineIndex, Sha256Hex};

use crate::files::{self, Replacement, StoreError};

/// The files `<machine>/<day>.json` and their index, which change together.
pub struct Days {
    root: PathBuf,
    index: Mutex<BTreeMap<Machine, MachineIndex>>,
}

impl Days {
    /// Loads the days that `machines` have under `root`.
    pub fn open<'a>(root: &Path, machines: impl Iterator<Item = &'a Machine>) -> io::Result<Self> {
        let mut index = BTreeMap::new();

        for machine in machines {
            let stored = files::load(&root.join(machine.as_str()), |name, bytes, changed| {
                let day: DayName = name.parse()?;

                DayFile::parse(bytes)?;

                Ok((changed, (day, Sha256Hex::of(bytes))))
            })?;

            if let Some(last_push) = stored.iter().map(|(changed, _)| *changed).max() {
                let days = stored.into_iter().map(|(_, day)| day).collect();

                index.insert(machine.clone(), MachineIndex { last_push, days });
            }
        }

        Ok(Self {
            root: root.to_owned(),
            index: Mutex::new(index),
        })
    }

    /// The hash of every stored day, for each machine that has one.
    pub fn index(&self) -> BTreeMap<Machine, MachineIndex> {
        self.lock().clone()
    }

    /// Validates `bytes` and stores them unchanged as the `day` of `machine`.
    pub fn put(&self, machine: &Machine, day: DayName, bytes: &[u8]) -> Result<(), StoreError> {
        DayFile::parse(bytes)?;

        let hash = Sha256Hex::of(bytes);
        let dir = self.root.join(machine.as_str());
        let replacement = Replacement::write(&dir, &day.to_string(), bytes)?;
        let mut index = self.lock();

        replacement.publish()?;

        // Read under the lock, so that a later push never gets an earlier time.
        let now = SystemTime::now().into();
        let stored = index.entry(machine.clone()).or_insert(MachineIndex {
            last_push: now,
            days: BTreeMap::new(),
        });

        stored.last_push = now;
        stored.days.insert(day, hash);

        Ok(())
    }

    /// The stored bytes of a day in the index.
    pub fn read(&self, machine: &Machine, day: DayName) -> io::Result<Option<Vec<u8>>> {
        let known = self
            .lock()
            .get(machine)
            .is_some_and(|stored| stored.days.contains_key(&day));

        known
            .then(|| files::read(&self.root.join(machine.as_str()), &day.to_string()))
            .transpose()
    }

    /// The content of a day in the index.
    pub fn day(&self, machine: &Machine, day: DayName) -> Result<Option<DayFile>> {
        let bytes = self.read(machine, day)?;

        Ok(bytes.map(|bytes| DayFile::parse(&bytes)).transpose()?)
    }

    fn lock(&self) -> MutexGuard<'_, BTreeMap<Machine, MachineIndex>> {
        self.index.lock().expect("no holder of the index panics")
    }
}
