use std::collections::BTreeMap;

use crate::hash::Sha256Hex;
use crate::invalid::Invalid;
use crate::names::Machine;

/// Why the token hashes of the machines were refused. No message repeats a malformed entry, which
/// could hold the token itself.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TokenHashError {
    /// The entry at this position, from 1, has no `=`.
    #[error("token hash {0}: no `=`")]
    NoEquals(usize),
    /// The entry at this position, from 1, has an invalid machine or hash.
    #[error("token hash {0}: {1}")]
    Invalid(usize, Invalid),
    /// A machine occurs twice.
    #[error("the machine {0} has two token hashes")]
    MachineTwice(Machine),
    /// Two machines share a hash.
    #[error("the machines {0} and {1} have the same token hash")]
    HashTwice(Machine, Machine),
}

/// The machine of each token hash, from entries like `<machine>=<hash>`.
///
/// # Errors
///
/// When an entry is malformed, or a machine or a hash occurs twice.
pub fn parse_token_hashes(
    entries: &[String],
) -> Result<BTreeMap<Sha256Hex, Machine>, TokenHashError> {
    let mut machines = BTreeMap::new();

    for (i, entry) in entries.iter().enumerate() {
        let position = i + 1;
        let invalid = |reason| TokenHashError::Invalid(position, reason);
        let (machine, hash) = entry
            .split_once('=')
            .ok_or(TokenHashError::NoEquals(position))?;
        let machine = Machine::new(machine).map_err(invalid)?;
        let hash = Sha256Hex::try_from(hash.to_owned()).map_err(invalid)?;

        if machines.values().any(|known| *known == machine) {
            return Err(TokenHashError::MachineTwice(machine));
        }

        if let Some(other) = machines.get(&hash) {
            return Err(TokenHashError::HashTwice(Machine::clone(other), machine));
        }

        machines.insert(hash, machine);
    }

    Ok(machines)
}
