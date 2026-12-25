//! Prints `job:<repository>` and a NUL for each running job, as a part of agent-sweep's scan. A job
//! counts as running unless its cgroup says otherwise, and a running job without a valid record is
//! an error, so a scan that succeeds never lacks a job.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::{fs, process};

use anyhow::{Context, ensure};
use clap::Parser;
use host_service::job::{self, Record};
use nix::libc;

#[derive(Parser)]
struct Cli {
    /// The cgroup of the user's systemd manager.
    manager: PathBuf,
    /// The home directory that holds the job records.
    home: PathBuf,
}

fn main() {
    let cli = Cli::parse();

    if let Err(err) = print_jobs(&cli.manager, &cli.home) {
        eprintln!("agent-sweep: {err:#}");
        process::exit(1);
    }
}

fn print_jobs(manager: &Path, home: &Path) -> anyhow::Result<()> {
    let unreadable = |path: &Path| format!("cannot read {}", path.display());
    let slice = manager.join(job::SLICE);
    let mut out = io::stdout().lock();

    // Without this a wrong path to the manager would look like a manager without jobs.
    fs::read_dir(manager).with_context(|| unreadable(manager))?;

    let units = match fs::read_dir(&slice) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        units => units.with_context(|| unreadable(&slice))?,
    };

    for unit in units {
        let unit = unit.with_context(|| unreadable(&slice))?;
        let name = unit.file_name();
        let name = name.to_string_lossy();

        if !name.starts_with(job::UNIT_PREFIX) || !runs(&unit.path()) {
            continue;
        }

        let unknown = || format!("cannot tell which repository the running {name} uses");
        let id = job::unit_id(&name)
            .context("invalid job id")
            .with_context(unknown)?;
        let record = Record::read(&job::dir(home, id)).with_context(unknown)?;

        ensure!(
            Path::new(&record.root).is_absolute(),
            "{}: relative repository path",
            unknown()
        );
        write!(out, "job:{}\0", record.root)?;
    }

    Ok(out.flush()?)
}

fn runs(unit: &Path) -> bool {
    match fs::read_to_string(unit.join("cgroup.events")) {
        Ok(events) => !events.lines().any(|line| line == "populated 0"),
        // The kernel answers ENODEV when the cgroup goes away after the open.
        Err(err) => !matches!(err.raw_os_error(), Some(libc::ENOENT | libc::ENODEV)),
    }
}
