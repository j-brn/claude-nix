//! Cargo's target directories: where they are, what their profile directories hold, and which of
//! it no recent build made or needed.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::io;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use nix::errno::Errno;
use nix::fcntl::{Flock, FlockArg, OFlag};
use serde::Deserialize;
use serde::de::IgnoredAny;
use walkdir::{DirEntry, WalkDir};

use crate::checks::{is_artifact_dir, is_idle, is_real_dir, open_below_root, read_beneath};
use crate::worktrees::NOT_SEARCHED;

const MAX_CARGO_TARGETS: usize = 64;

// A target directory of 10 GiB has about 1,600 units and 1.2 MB of fingerprints.
const MAX_DIRS: usize = 200_000;
const MAX_UNIT_FINGERPRINTS: usize = 256;
const MAX_FINGERPRINT_BYTES: u64 = 1 << 20;
const MAX_TARGET_FINGERPRINT_BYTES: u64 = 64 << 20;
const MAX_HASH_BYTES: u64 = 32;

// Cargo writes the first only when it creates the directory itself.
const TARGET_MARKERS: [&str; 2] = ["CACHEDIR.TAG", ".rustc_info.json"];

/// What cargo keeps in a target directory besides the profile directories.
pub(crate) const CARGO_HOUSEKEEPING: [&str; 3] = ["tmp", TARGET_MARKERS[0], TARGET_MARKERS[1]];

// The files that cargo locks in a profile directory during a build. With `build.build-dir` set,
// `.cargo-lock` is in the profile directory of the target directory and `.cargo-build-lock` in
// the one of the build directory. Older cargo has only `.cargo-lock`.
const CARGO_LOCKS: [&str; 2] = [".cargo-lock", ".cargo-build-lock"];

const PROFILE_MARKERS: [&str; 3] = [".fingerprint", CARGO_LOCKS[0], CARGO_LOCKS[1]];

/// The profile directories of one target directory, in which no cargo can build while this lives.
pub(crate) struct LockedProfiles<'a> {
    root: &'a Path,
    dirs: Vec<PathBuf>,
    _locks: Vec<Flock<OwnedFd>>,
}

/// A directory to delete.
pub(crate) struct Unused {
    pub(crate) path: PathBuf,
    /// What to delete first, so that cargo and rustc build anew when the removal stops halfway.
    pub(crate) first: Vec<PathBuf>,
}

/// A directory `build/<package>/<hash>` of cargo 1.100 and later.
struct Unit {
    path: PathBuf,
    /// One per target of the package after `cargo doc`, otherwise at most one.
    fingerprints: Vec<PathBuf>,
    is_used: bool,
}

#[derive(Deserialize)]
struct Fingerprint {
    deps: Vec<Dependency>,
}

// Cargo writes a dependency as an array of these values.
#[derive(Deserialize)]
struct Dependency {
    _package: IgnoredAny,
    _name: IgnoredAny,
    _public: IgnoredAny,
    hash: u64,
}

impl<'a> LockedProfiles<'a> {
    /// Takes the locks that cargo holds during a build, or returns `None` while one is held.
    pub(crate) fn lock(root: &'a Path, target: &Path) -> Result<Option<Self>> {
        let mut dirs = Vec::new();
        let mut locks = Vec::new();

        for dir in profile_dirs(target) {
            let files: Vec<PathBuf> = CARGO_LOCKS
                .iter()
                .map(|name| dir.join(name))
                .filter(|file| file.exists())
                .collect();

            for file in &files {
                let fd = open_below_root(root, file, OFlag::O_RDONLY | OFlag::O_NONBLOCK)
                    .with_context(|| file.display().to_string())?;

                match Flock::lock(fd, FlockArg::LockExclusiveNonblock) {
                    Ok(lock) => locks.push(lock),
                    Err((_, Errno::EWOULDBLOCK)) => return Ok(None),
                    Err((_, err)) => bail!("{}: {err}", file.display()),
                }
            }

            if !files.is_empty() {
                dirs.push(dir);
            }
        }

        Ok(Some(Self {
            root,
            dirs,
            _locks: locks,
        }))
    }

    /// The build units that no build of the last `age` made or needed.
    // With noatime a use leaves no trace, so the units a recent one depends on count as used. They
    // can be in another profile directory: `--target` builds keep proc macros in the host's. The
    // binaries that a test needs are not among its dependencies, so cargo may build them again.
    pub(crate) fn unused_units(&self, age: Duration) -> Result<Vec<Unused>> {
        let mut used = Vec::new();
        let mut idle: Vec<Unit> = Vec::new();
        let mut idle_by_hash: HashMap<u64, Vec<usize>> = HashMap::new();

        // Older cargo has `build/<package>-<hash>/out` at the same depth.
        for path in self.dirs_in("build", 2)? {
            if !path.file_name().is_some_and(is_unit_hash) {
                continue;
            }

            if !is_idle(&path, &[], age) {
                used.append(&mut fingerprints(&path)?);
                continue;
            }

            // Cargo writes the fingerprint last, so it builds a unit without one again.
            match self.idle_unit(path) {
                Ok((unit, hashes)) => {
                    for hash in hashes {
                        idle_by_hash.entry(hash).or_default().push(idle.len());
                    }

                    idle.push(unit);
                }
                Err(err) => eprintln!("agent-sweep: kept a build unit: {err:#}"),
            }
        }

        let mut bytes_left = MAX_TARGET_FINGERPRINT_BYTES;

        while let Some(fingerprint) = used.pop() {
            for dep in self.read_deps(&fingerprint, &mut bytes_left)? {
                for index in idle_by_hash.remove(&dep.hash).unwrap_or_default() {
                    let unit = &mut idle[index];

                    unit.is_used = true;
                    used.append(&mut unit.fingerprints);
                }
            }
        }

        Ok(idle
            .into_iter()
            .filter(|unit| !unit.is_used)
            .map(|unit| Unused {
                first: vec![unit.path.join("fingerprint")],
                path: unit.path,
            })
            .collect())
    }

    /// The incremental data of the crates that no build of the last `age` compiled.
    // rustc crashes on each build when it finds a dep-graph.bin without its query-cache.bin.
    pub(crate) fn unused_incremental(&self, age: Duration) -> Result<Vec<Unused>> {
        self.dirs_in("incremental", 1)?
            .into_iter()
            .filter(|path| is_idle(path, &[], age))
            .map(|path| {
                let first = dirs_below([path.clone()], 1)?
                    .iter()
                    .map(|session| session.join("dep-graph.bin"))
                    .collect();

                Ok(Unused { path, first })
            })
            .collect()
    }

    fn dirs_in(&self, name: &str, depth: usize) -> Result<Vec<PathBuf>> {
        dirs_below(self.dirs.iter().map(|dir| dir.join(name)), depth)
    }

    fn idle_unit(&self, path: PathBuf) -> Result<(Unit, Vec<u64>)> {
        let fingerprints = fingerprints(&path)?;
        let hashes = fingerprints
            .iter()
            .filter_map(|fingerprint| self.read_hash(fingerprint).transpose())
            .collect::<Result<_>>()?;
        let unit = Unit {
            path,
            fingerprints,
            is_used: false,
        };

        Ok((unit, hashes))
    }

    // Cargo empties the file when it starts to build the unit, and fills it when it is done with
    // the hexadecimal digits of the hash's bytes, lowest byte first.
    fn read_hash(&self, fingerprint: &Path) -> Result<Option<u64>> {
        let file = fingerprint.with_extension("");
        let named = || file.display().to_string();
        let content = read_beneath(self.root, &file, MAX_HASH_BYTES).with_context(named)?;

        if content.is_empty() {
            return Ok(None);
        }

        let digits = str::from_utf8(&content).with_context(named)?;
        let hash = u64::from_str_radix(digits, 16).with_context(named)?;

        Ok(Some(hash.swap_bytes()))
    }

    fn read_deps(&self, file: &Path, bytes_left: &mut u64) -> Result<Vec<Dependency>> {
        let named = || file.display().to_string();
        let content = read_beneath(self.root, file, MAX_FINGERPRINT_BYTES).with_context(named)?;

        *bytes_left = bytes_left
            .checked_sub(content.len() as u64)
            .context("too many bytes of fingerprints in this target")
            .with_context(named)?;

        let fingerprint: Fingerprint = serde_json::from_slice(&content).with_context(named)?;

        Ok(fingerprint.deps)
    }
}

/// The target directories next to a `Cargo.toml` in `checkout`, without those of other
/// repositories and worktrees in it and those with files that git tracks.
pub(crate) fn cargo_targets(root: &Path, checkout: &Path) -> io::Result<Vec<PathBuf>> {
    let mut found = WalkDir::new(checkout)
        .into_iter()
        .filter_entry(|entry| {
            entry.depth() == 0
                || entry.file_type().is_dir()
                    && !NOT_SEARCHED.iter().any(|skip| entry.file_name() == *skip)
                    && entry.file_name() != ".git"
                    && !entry.path().join(".git").exists()
        })
        .filter_map(Result::ok)
        .filter(|dir| dir.path().join("Cargo.toml").is_file())
        .map(|dir| dir.path().join("target"))
        .filter(|target| {
            is_real_dir(target)
                && TARGET_MARKERS
                    .iter()
                    .any(|marker| target.join(marker).exists())
        });
    let mut targets = Vec::new();

    for target in found.by_ref().take(MAX_CARGO_TARGETS) {
        if is_artifact_dir(root, &target, checkout)? {
            targets.push(target);
        }
    }

    if found.next().is_some() {
        eprintln!(
            "agent-sweep: {}: swept only the first {MAX_CARGO_TARGETS} target directories",
            checkout.display()
        );
    }

    Ok(targets)
}

/// The profile directories in `target`.
pub(crate) fn profile_dirs(target: &Path) -> Vec<PathBuf> {
    WalkDir::new(target)
        .min_depth(1)
        .max_depth(2)
        .into_iter()
        .filter_entry(|entry| entry.file_type().is_dir())
        .filter_map(Result::ok)
        .map(DirEntry::into_path)
        .filter(|dir| {
            PROFILE_MARKERS
                .iter()
                .any(|marker| dir.join(marker).exists())
        })
        .collect()
}

/// What to delete first of a whole profile directory: what cargo and rustc trust, and then all
/// but its markers, so that a later run still finds it when the removal stops halfway.
pub(crate) fn profile_removal_order(profile: &Path) -> Result<Vec<PathBuf>> {
    let mut first = dirs_below([profile.join(".fingerprint")], 1)?;
    let units = dirs_below([profile.join("build")], 2)?;
    let sessions = dirs_below([profile.join("incremental")], 2)?;

    first.extend(units.iter().map(|unit| unit.join("fingerprint")));
    first.extend(sessions.iter().map(|session| session.join("dep-graph.bin")));

    for entry in WalkDir::new(profile).min_depth(1).max_depth(1) {
        let entry = entry?;

        if !PROFILE_MARKERS
            .iter()
            .any(|name| entry.file_name() == *name)
        {
            first.push(entry.into_path());
        }
    }

    Ok(first)
}

fn dirs_below(dirs: impl IntoIterator<Item = PathBuf>, depth: usize) -> Result<Vec<PathBuf>> {
    let mut found = Vec::new();

    for dir in dirs.into_iter().filter(|dir| is_real_dir(dir)) {
        for entry in WalkDir::new(&dir).min_depth(depth).max_depth(depth) {
            let entry = entry?;

            if entry.file_type().is_dir() {
                found.push(entry.into_path());
            }

            ensure!(
                found.len() <= MAX_DIRS,
                "{}: more than {MAX_DIRS} directories",
                dir.display()
            );
        }
    }

    Ok(found)
}

fn is_unit_hash(name: &OsStr) -> bool {
    name.len() == 16 && name.as_encoded_bytes().iter().all(u8::is_ascii_hexdigit)
}

fn fingerprints(unit: &Path) -> Result<Vec<PathBuf>> {
    let dir = unit.join("fingerprint");
    let mut found = Vec::new();

    if !is_real_dir(&dir) {
        return Ok(found);
    }

    for entry in WalkDir::new(&dir).min_depth(1).max_depth(1) {
        let file = entry?.into_path();

        if file.extension() == Some(OsStr::new("json")) {
            found.push(file);
        }

        ensure!(
            found.len() <= MAX_UNIT_FINGERPRINTS,
            "{}: more than {MAX_UNIT_FINGERPRINTS} fingerprints",
            dir.display()
        );
    }

    Ok(found)
}
