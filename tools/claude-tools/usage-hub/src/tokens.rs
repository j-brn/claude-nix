//! The machines that may use the service, each known by the hash of its token.

use std::collections::BTreeMap;

use tokio::sync::{Semaphore, SemaphorePermit};
use usage_format::{Machine, Sha256Hex, TokenHashError, parse_token_hashes};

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
    pub fn new(entries: &[String]) -> Result<Self, TokenHashError> {
        let callers = parse_token_hashes(entries)?
            .into_iter()
            .map(|(hash, machine)| {
                let uploads = Semaphore::new(MAX_UPLOADS);

                (hash, Caller { machine, uploads })
            })
            .collect();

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
