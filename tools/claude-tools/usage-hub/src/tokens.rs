//! The machines that may use the service, each known by the hash of its token.

use std::collections::BTreeMap;

use anyhow::{Context, Result, bail, ensure};
use tokio::sync::{Semaphore, SemaphorePermit};
use usage_format::{Machine, Sha256Hex};

const MAX_UPLOADS: usize = 2;

/// The turn of one upload, which ends when it is dropped.
pub type Upload = SemaphorePermit<'static>;

/// A machine with a token.
pub struct Caller {
    pub machine: Machine,
    uploads: Semaphore,
}

impl Caller {
    /// Waits until fewer than two uploads of the machine run.
    pub async fn start_upload(&'static self) -> Upload {
        self.uploads
            .acquire()
            .await
            .expect("the semaphore is never closed")
    }
}

/// The caller of each token hash.
pub struct Tokens(BTreeMap<Sha256Hex, Caller>);

impl Tokens {
    /// Takes entries like `<machine>=<hash>`, and refuses a machine or a hash that occurs twice.
    /// An error does not repeat a malformed entry, which could hold the token itself.
    pub fn new(entries: &[String]) -> Result<Self> {
        let mut callers: BTreeMap<_, Caller> = BTreeMap::new();

        for (i, entry) in entries.iter().enumerate() {
            let position = || format!("token hash {}", i + 1);
            let (machine, hash) = entry
                .split_once('=')
                .context("no `=`")
                .with_context(position)?;
            let machine = Machine::new(machine).with_context(position)?;
            let hash = Sha256Hex::try_from(hash.to_owned()).with_context(position)?;

            ensure!(
                !callers.values().any(|known| known.machine == machine),
                "the machine {machine} has two token hashes"
            );

            if let Some(other) = callers.get(&hash) {
                bail!(
                    "the machines {} and {machine} have the same token hash",
                    other.machine
                );
            }

            let uploads = Semaphore::new(MAX_UPLOADS);

            callers.insert(hash, Caller { machine, uploads });
        }

        Ok(Self(callers))
    }

    /// The caller that `token` belongs to.
    pub fn caller(&self, token: &str) -> Option<&Caller> {
        self.0.get(&Sha256Hex::of(token.as_bytes()))
    }

    /// Every machine with a token.
    pub fn machines(&self) -> impl Iterator<Item = &Machine> {
        self.0.values().map(|caller| &caller.machine)
    }
}
