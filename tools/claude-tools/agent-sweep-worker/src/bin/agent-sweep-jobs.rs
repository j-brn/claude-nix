//! Prints `job:<repository>` and a NUL for each running job or session, as a part of agent-sweep's
//! scan. One counts as running unless its cgroup says otherwise. A running one without a valid
//! record, or any other running unit beside them, is an error, so a scan that succeeds lacks none.

use std::ffi::OsStr;
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::{fs, process};

use anyhow::{Context, bail, ensure};
use clap::Parser;
use host_service::job::{self, Record};
use nix::libc;

const MAX_ROOT: u64 = 4096;

#[derive(Parser)]
struct Cli {
    /// The cgroup of the user's systemd manager.
    manager: PathBuf,
    /// The home directory that holds the job records.
    home: PathBuf,
    /// The directory that holds the session records.
    sessions: PathBuf,
}

fn main() {
    let cli = Cli::parse();

    if let Err(err) = print_jobs(&cli) {
        eprintln!("agent-sweep: {err:#}");
        process::exit(1);
    }
}

fn print_jobs(cli: &Cli) -> anyhow::Result<()> {
    let unreadable = |path: &Path| format!("cannot read {}", path.display());
    let slice = cli.manager.join(job::SLICE);
    let mut out = io::stdout().lock();

    // Without this a wrong path to the manager would look like a manager without jobs.
    fs::read_dir(&cli.manager).with_context(|| unreadable(&cli.manager))?;

    let units = match fs::read_dir(&slice) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        units => units.with_context(|| unreadable(&slice))?,
    };

    for unit in units {
        let unit = unit.with_context(|| unreadable(&slice))?;
        let name = unit.file_name();
        let name = name.to_string_lossy();

        if unit.file_type().is_ok_and(|kind| !kind.is_dir()) || !runs(&unit.path()) {
            continue;
        }

        let unknown = || format!("cannot tell which repository the running {name} uses");
        let root = root(cli, &name).with_context(unknown)?;

        ensure!(
            Path::new(OsStr::from_bytes(&root)).is_absolute(),
            "{}: relative repository path",
            unknown()
        );
        out.write_all(&[b"job:", &*root, b"\0"].concat())?;
    }

    Ok(out.flush()?)
}

fn root(cli: &Cli, unit: &str) -> anyhow::Result<Vec<u8>> {
    if unit.starts_with(job::UNIT_PREFIX) {
        let id = job::unit_id(unit).context("invalid job id")?;

        return Ok(Record::read(&job::dir(&cli.home, id))?.root.into_bytes());
    }

    if unit.starts_with(job::SESSION_PREFIX) {
        return Ok(job::read_private(&cli.sessions.join(unit), MAX_ROOT)?);
    }

    bail!("neither a job nor a session")
}

fn runs(unit: &Path) -> bool {
    match fs::read_to_string(unit.join("cgroup.events")) {
        Ok(events) => !events.lines().any(|line| line == "populated 0"),
        // The kernel answers ENODEV when the cgroup goes away after the open.
        Err(err) => !matches!(err.raw_os_error(), Some(libc::ENOENT | libc::ENODEV)),
    }
}
