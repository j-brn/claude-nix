//! The jobs of all repositories, as the list shows them.

use std::io;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use host_service::job::{self, Record, State, Status};
use host_service::session_name;

// Until it has the answer, a followed log shows nothing new and does not see Ctrl-C.
const END_TIMEOUT: Duration = Duration::from_secs(1);

/// A job with its state when the list was made.
pub(crate) struct Job {
    pub(crate) record: Record,
    pub(crate) repository: String,
    pub(crate) state: State,
    /// How long it has run, or did until it ended.
    pub(crate) time: String,
}

impl Job {
    /// Asks the program `systemctl` whether the job's command still runs, and returns how it ended
    /// when it does not.
    ///
    /// # Errors
    ///
    /// Fails when `systemctl` does not answer within a second.
    pub(crate) fn end(&self, systemctl: &Path) -> io::Result<Option<State>> {
        let states = job::states(Command::new(systemctl), &[&self.record.id], END_TIMEOUT)?;

        Ok(states
            .into_iter()
            .map(|status| status.state)
            .find(|state| !state.runs()))
    }
}

/// The jobs of `records` with their states, and whether `systemctl` told them; without its answer
/// every state is unknown.
pub(crate) fn with_states(home: &Path, systemctl: &Path, records: Vec<Record>) -> (Vec<Job>, bool) {
    let ids: Vec<&str> = records.iter().map(|record| record.id.as_str()).collect();
    let answer = job::states(Command::new(systemctl), &ids, job::STATES_TIMEOUT);
    let answered = answer.is_ok();
    let unknown = Status {
        state: State::Unknown,
        ended: None,
    };
    let states = answer.unwrap_or_else(|_| vec![unknown; ids.len()]);
    let jobs = records
        .into_iter()
        .zip(states)
        .map(|(record, status)| Job {
            repository: repository(&record, home),
            time: record.run_time(home, status),
            state: status.state,
            record,
        })
        .collect();

    (jobs, answered)
}

// As a session there is listed.
fn repository(record: &Record, home: &Path) -> String {
    session_name(Path::new(&record.root), home)
        .to_string_lossy()
        .into_owned()
}

/// Whether `is` holds for the name or the repository of `record`.
pub(crate) fn named(record: &Record, home: &Path, is: impl Fn(&str) -> bool) -> bool {
    is(&record.name) || is(&repository(record, home))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A record of the job `name` in `root`.
    pub(crate) fn record(root: &str, name: &str) -> Record {
        Record {
            id: "1-1".into(),
            name: name.into(),
            root: root.into(),
            dev: 0,
            ino: 0,
            git: true,
            cwd: root.into(),
            cmd: String::new(),
            reason: String::new(),
            gpu: false,
            started: 0,
        }
    }
}
