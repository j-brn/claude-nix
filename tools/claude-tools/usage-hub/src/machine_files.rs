//! The latest content of one kind that every machine has sent.

use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::time::SystemTime;

use usage_format::{Int53, Invalid, Machine};

use crate::files::{self, Replacement, StoreError};

/// What a machine has sent, and when.
pub struct Received<T> {
    pub at: Int53,
    pub content: T,
}

/// The files `<machine>.json` of one directory and their content, which change together.
pub struct MachineFiles<T> {
    dir: PathBuf,
    parse: fn(&[u8]) -> Result<T, Invalid>,
    received: Mutex<BTreeMap<Machine, Received<T>>>,
}

impl<T: Clone> MachineFiles<T> {
    /// Loads the files in `dir`, except those of a machine that `has_token` refuses.
    pub fn open(
        dir: PathBuf,
        parse: fn(&[u8]) -> Result<T, Invalid>,
        has_token: impl Fn(&Machine) -> bool,
    ) -> io::Result<Self> {
        let mut received: BTreeMap<_, _> = files::load(&dir, |name, bytes, at| {
            let content = parse(bytes)?;

            Ok((Machine::new(name)?, Received { at, content }))
        })?
        .into_iter()
        .collect();

        received.retain(|machine, _| has_token(machine));

        Ok(Self {
            dir,
            parse,
            received: Mutex::new(received),
        })
    }

    /// Validates `bytes` and stores them in place of what `machine` sent before.
    pub fn put(&self, machine: &Machine, bytes: &[u8]) -> Result<(), StoreError> {
        let content = (self.parse)(bytes)?;
        let replacement = Replacement::write(&self.dir, machine.as_str(), bytes)?;
        let mut received = self.lock();

        replacement.publish()?;

        // Read under the lock, so that a later push never gets an earlier time.
        let at = SystemTime::now().into();

        received.insert(machine.clone(), Received { at, content });

        Ok(())
    }

    /// When each machine sent its content.
    pub fn times(&self) -> BTreeMap<Machine, Int53> {
        self.lock()
            .iter()
            .map(|(machine, received)| (machine.clone(), received.at))
            .collect()
    }

    /// What each machine sent last.
    pub fn contents(&self) -> BTreeMap<Machine, T> {
        self.lock()
            .iter()
            .map(|(machine, received)| (machine.clone(), received.content.clone()))
            .collect()
    }

    /// What each machine sent last, with its time.
    pub fn lock(&self) -> MutexGuard<'_, BTreeMap<Machine, Received<T>>> {
        self.received.lock().expect("no holder of the files panics")
    }
}
