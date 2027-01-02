use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::invalid::{Invalid, canonical};
use crate::names::TaskName;

/// The most tasks of a machine that are named.
pub const MAX_TASK_NAMES: usize = 1000;

/// The given name of each task id of a machine, for at most [`MAX_TASK_NAMES`] tasks.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct TaskNames {
    names: BTreeMap<TaskName, TaskName>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Unchecked {
    names: BTreeMap<TaskName, TaskName>,
}

impl TaskNames {
    /// Takes the names, by task id.
    ///
    /// # Errors
    ///
    /// When there are more than [`MAX_TASK_NAMES`].
    pub fn new(names: BTreeMap<TaskName, TaskName>) -> Result<Self, Invalid> {
        if names.len() > MAX_TASK_NAMES {
            return Err(Invalid::TooManyTaskNames);
        }

        Ok(Self { names })
    }

    /// Reads the names from their JSON.
    ///
    /// # Errors
    ///
    /// When `json` has another shape or an invalid name, names too many tasks, or is not in the
    /// form that serializing the names gives.
    pub fn parse(json: &[u8]) -> Result<Self, Invalid> {
        let read: Unchecked = serde_json::from_slice(json)?;

        canonical(Self::new(read.names)?, json)
    }

    /// The given name of the task `id`.
    pub fn name(&self, id: &str) -> Option<&TaskName> {
        self.names.get(&TaskName::new(id).ok()?)
    }

    /// The names by task id.
    pub fn names(&self) -> &BTreeMap<TaskName, TaskName> {
        &self.names
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_names_have_one_shape() {
        let json = r#"{"names":{"task-1220-0815":"away-days","task-1231-0900":"usage"}}"#;
        let names = TaskNames::parse(json.as_bytes()).unwrap();

        assert_eq!(serde_json::to_string(&names).unwrap(), json);
        assert_eq!(names.name("task-1220-0815").unwrap().as_str(), "away-days");
        assert_eq!(names.name("task-0101-0000"), None);
        assert_eq!(names.name("../x"), None);
        assert_eq!(
            serde_json::to_string(&TaskNames::default()).unwrap(),
            r#"{"names":{}}"#
        );

        for (from, to) in [
            ("task-1220-0815", "../x"),
            ("away-days", "Away"),
            ("away-days", "a\\nb"),
            ("\"away-days\"", "null"),
            ("{\"names\"", "{\"x\":1,\"names\""),
            ("names", "name"),
            // Not canonical: spacing, order, a key twice and an escape.
            (":", ": "),
            ("task-1231-0900", "task-0101-0000"),
            ("task-1231-0900", "task-1220-0815"),
            ("away", "\\u0061way"),
        ] {
            let bad = json.replacen(from, to, 1);

            assert_ne!(bad, json);
            assert!(TaskNames::parse(bad.as_bytes()).is_err(), "{bad}");
        }
    }

    #[test]
    fn at_most_a_thousand_tasks_are_named() {
        let mut names: BTreeMap<TaskName, TaskName> = (0..MAX_TASK_NAMES)
            .map(|i| TaskName::new(format!("task-{i}")).unwrap())
            .map(|id| (id.clone(), id))
            .collect();
        let full = TaskNames::new(names.clone()).unwrap();
        let json = serde_json::to_vec(&full).unwrap();

        assert_eq!(TaskNames::parse(&json), Ok(full));

        let more = TaskName::new("more").unwrap();
        names.insert(more.clone(), more);
        let json = serde_json::to_vec(&serde_json::json!({ "names": names })).unwrap();

        assert_eq!(TaskNames::parse(&json), Err(Invalid::TooManyTaskNames));
        assert_eq!(TaskNames::new(names), Err(Invalid::TooManyTaskNames));
    }
}
