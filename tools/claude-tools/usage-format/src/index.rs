use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::day_name::DayName;
use crate::hash::Sha256Hex;
use crate::int53::Int53;
use crate::invalid::Invalid;
use crate::names::Machine;

/// What the service stores, for the host that asks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Index {
    /// The machine that the caller's token belongs to.
    #[serde(rename = "self")]
    pub caller: Machine,
    /// The machines that have stored anything.
    pub machines: BTreeMap<Machine, MachineIndex>,
}

/// What the service stores of one machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MachineIndex {
    /// When the machine last stored something, in seconds since the epoch.
    pub last_push: Int53,
    /// The hash of each stored day's bytes.
    pub days: BTreeMap<DayName, Sha256Hex>,
}

/// The task days that the service stores of the calling machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskIndex {
    /// The hash of each stored day's bytes.
    pub days: BTreeMap<DayName, Sha256Hex>,
}

impl TaskIndex {
    /// Reads a task index from its JSON. Its days can lie after tomorrow.
    ///
    /// # Errors
    ///
    /// When `json` has another shape or an invalid day or hash.
    pub fn parse(json: &[u8]) -> Result<Self, Invalid> {
        Ok(serde_json::from_slice(json)?)
    }
}

impl Index {
    /// Reads an index from its JSON. Its days can lie after tomorrow.
    ///
    /// # Errors
    ///
    /// When `json` has another shape or an invalid name.
    pub fn parse(json: &[u8]) -> Result<Self, Invalid> {
        Ok(serde_json::from_slice(json)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_index_has_one_shape() {
        let json = format!(
            r#"{{"self":"one","machines":{{"two":{{"last_push":5,"days":{{"2026-12-01":"{}"}}}}}}}}"#,
            "0".repeat(64)
        );
        let index = Index::parse(json.as_bytes()).unwrap();

        assert_eq!(serde_json::to_string(&index).unwrap(), json);

        for (from, to) in [
            ("two", "../two"),
            ("two", "limits"),
            ("2026-12-01", "../../x"),
            ("2026-12-01", "2026-11-30"),
            ("\"0", "\"x"),
            ("5", "null"),
            ("\"self\"", "\"x\":1,\"self\""),
        ] {
            let bad = json.replacen(from, to, 1);

            assert_ne!(bad, json);
            assert!(Index::parse(bad.as_bytes()).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_task_index_has_one_shape() {
        let json = format!(r#"{{"days":{{"2027-01-01":"{}"}}}}"#, "0".repeat(64));
        let index = TaskIndex::parse(json.as_bytes()).unwrap();

        assert_eq!(serde_json::to_string(&index).unwrap(), json);

        for (from, to) in [
            ("2027-01-01", "../../x"),
            ("2027-01-01", "2026-11-30"),
            ("\"0", "\"x"),
            ("\"days\"", "\"x\":1,\"days\""),
            ("\"days\"", "\"day\""),
        ] {
            let bad = json.replacen(from, to, 1);

            assert_ne!(bad, json);
            assert!(TaskIndex::parse(bad.as_bytes()).is_err(), "{bad}");
        }
    }
}
