//! The state the host helpers share about unlocks: when the last one was seen, and the sessions
//! whose user answered an unlock screen with Deny.

use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::{fs, io, process};

use host_service::prompt::UNLOCK_DENIED;
use host_service::{open_regular, private_dir};

use crate::locks::prompt_dir;

const LONGEST: Duration = Duration::from_secs(8 * 60 * 60);
// More than a time in seconds and nanoseconds takes.
const MARKER_LIMIT: u64 = 64;

/// Whether a session gets no unlock screen because its user denied one, as every helper of the
/// session sees it. The silence ends with the next unlock that a helper of any session or F7 saw,
/// and after 8 hours at the latest.
pub struct Silence {
    dir: PathBuf,
    stamp: PathBuf,
    marker: PathBuf,
    // The last denial, if its marker could not be written.
    unwritten: Mutex<Option<Unwritten>>,
}

#[derive(Clone, PartialEq)]
struct Unwritten {
    at: SystemTime,
    unlock: Option<String>,
}

/// What a [`Silence`] knew at one moment, to tell later what came after it. It is compared with the
/// files and not with the clock, which may have been set meanwhile.
pub struct Snapshot {
    denial: Option<(u64, SystemTime)>,
    unwritten: Option<Unwritten>,
    unlock: Option<String>,
}

impl Silence {
    /// The silence of the session with the unit name `unit`, kept in the [`prompt_dir`] of the
    /// user's runtime directory `runtime`.
    pub fn new(runtime: &Path, unit: impl AsRef<OsStr>) -> Self {
        let dir = prompt_dir(runtime);
        let mut marker = unit.as_ref().to_owned();

        marker.push(UNLOCK_DENIED);

        Self {
            stamp: dir.join("unlocked"),
            marker: dir.join(marker),
            dir,
            unwritten: Mutex::default(),
        }
    }

    /// Whether the user denied an unlock screen of the session, no unlock was seen since, and that
    /// was less than 8 hours ago.
    pub fn is_silent(&self) -> bool {
        let unwritten = self.lock_unwritten().as_ref().is_some_and(|denial| {
            denial.at.elapsed().is_ok_and(|age| age < LONGEST)
                && !self.unlocked_after(denial.unlock.as_deref())
        });

        unwritten
            || self.marked().is_ok_and(|(stamp, age)| {
                age < LONGEST && self.last_unlock().is_ok_and(|last| last == stamp)
            })
    }

    /// Silences the session. Called for a Deny of the user only, not for a screen that ended in
    /// another way.
    ///
    /// # Errors
    ///
    /// Fails when the marker cannot be written; only this `Silence` then knows of the denial.
    pub fn deny(&self) -> io::Result<()> {
        let mut unwritten = self.lock_unwritten();
        // Taken before the marker is tried, so that an unlock during that counts as later.
        let denial = Unwritten {
            at: SystemTime::now(),
            unlock: self.last_unlock().ok(),
        };
        let written = self.write_marker();

        *unwritten = written.is_err().then_some(denial);

        written
    }

    /// Records that the vault was unlocked, which ends the silence of every session.
    ///
    /// # Errors
    ///
    /// Fails when the stamp cannot be written; a denial that only this `Silence` knows of ends all
    /// the same.
    pub fn note_unlock(&self) -> io::Result<()> {
        // Held until the stamp is written, so that no denial comes between the two.
        let mut unwritten = self.lock_unwritten();

        *unwritten = None;

        self.write_stamp()
    }

    /// What is known now.
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            denial: self.last_denial(),
            unwritten: self.lock_unwritten().clone(),
            unlock: self.last_unlock().ok(),
        }
    }

    /// Whether a helper of any session or F7 saw an unlock after `then`.
    pub fn unlocked_since(&self, then: &Snapshot) -> bool {
        self.unlocked_after(then.unlock.as_deref())
    }

    /// Records an unlock for keys in an agent that held none when it was listed after `empty` was
    /// taken. It does nothing when an unlock was recorded since then, because a second record would
    /// end a denial that came after it, nor when the user denied a screen of the session since then,
    /// because the keys may be older than that denial.
    ///
    /// # Errors
    ///
    /// Fails when the stamp cannot be written.
    pub fn note_keys(&self, empty: &Snapshot) -> io::Result<()> {
        // Held until the stamp is written, so that no denial comes between it and the check.
        let mut unwritten = self.lock_unwritten();
        let denial = self.last_denial();
        let denied = (denial.is_some() && denial != empty.denial)
            || (unwritten.is_some() && *unwritten != empty.unwritten);

        if denied {
            return Ok(());
        }

        *unwritten = None;

        if self.unlocked_since(empty) {
            return Ok(());
        }

        self.write_stamp()
    }

    fn lock_unwritten(&self) -> MutexGuard<'_, Option<Unwritten>> {
        self.unwritten
            .lock()
            .expect("nothing panics holding the unwritten denial")
    }

    fn write_marker(&self) -> io::Result<()> {
        self.need_dir()?;

        // Of its own per process, so a reader sees the old marker or the new one, never a part.
        let mut new = self.marker.clone().into_os_string();

        new.push(format!(".{}", process::id()));

        create(Path::new(&new))
            .and_then(|mut file| file.write_all(self.last_unlock()?.as_bytes()))
            .and_then(|()| fs::rename(&new, &self.marker))
            .inspect_err(|_| _ = fs::remove_file(&new))
    }

    fn write_stamp(&self) -> io::Result<()> {
        self.need_dir()?;

        // Truncating a file that is empty may keep its time.
        create(&self.stamp)?.write_all(b"\n")
    }

    fn unlocked_after(&self, then: Option<&str>) -> bool {
        then.is_some_and(|then| self.last_unlock().is_ok_and(|now| now != then))
    }

    // A new marker is written while the old one still exists, so their inodes differ even when
    // their times do not.
    fn last_denial(&self) -> Option<(u64, SystemTime)> {
        let marker = fs::symlink_metadata(&self.marker).ok()?;

        Some((marker.ino(), marker.modified().ok()?))
    }

    fn need_dir(&self) -> io::Result<()> {
        if private_dir(&self.dir) {
            Ok(())
        } else {
            Err(io::Error::other("no private prompt directory"))
        }
    }

    // Without a stamp no unlock was seen yet, which is a state like any other: the first unlock
    // ends it.
    fn last_unlock(&self) -> io::Result<String> {
        match fs::symlink_metadata(&self.stamp) {
            Ok(meta) => {
                let since = meta
                    .modified()?
                    .duration_since(UNIX_EPOCH)
                    .map_err(io::Error::other)?;

                Ok(format!("{}.{:09}", since.as_secs(), since.subsec_nanos()))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok("none".to_string()),
            Err(e) => Err(e),
        }
    }

    // Both from one open file, since another helper may replace the marker at any time.
    fn marked(&self) -> io::Result<(String, Duration)> {
        let file = open_regular(&self.marker)?;
        // A time in the future, after the clock was set back, would silence for longer.
        let age = SystemTime::now()
            .duration_since(file.metadata()?.modified()?)
            .map_err(io::Error::other)?;
        let mut stamp = String::new();

        file.take(MARKER_LIMIT).read_to_string(&mut stamp)?;

        Ok((stamp, age))
    }
}

fn create(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::{env, thread};

    use test_support::unique;

    use super::*;

    const UNIT: &str = "claude-jail-7";

    fn runtime() -> PathBuf {
        let dir = env::temp_dir().join(unique("host-prompt-silence"));

        fs::create_dir(&dir).unwrap();

        dir
    }

    fn at(path: &Path, time: SystemTime) {
        File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(time)
            .unwrap();
    }

    #[test]
    fn a_deny_silences_every_helper_of_its_session_until_an_unlock() {
        let runtime = runtime();
        let (ssh, exec) = (Silence::new(&runtime, UNIT), Silence::new(&runtime, UNIT));
        let other = Silence::new(&runtime, "claude-jail-8");

        assert!(!ssh.is_silent());
        other.note_unlock().unwrap();
        at(&ssh.stamp, SystemTime::now() - Duration::from_secs(60));
        ssh.deny().unwrap();
        assert!(ssh.is_silent() && exec.is_silent());
        assert!(!other.is_silent());

        other.note_unlock().unwrap();
        assert!(!ssh.is_silent() && !exec.is_silent());
    }

    #[test]
    fn a_deny_before_any_unlock_was_seen_lasts_until_the_first() {
        let silence = Silence::new(&runtime(), UNIT);

        silence.deny().unwrap();
        assert!(silence.is_silent());
        silence.note_unlock().unwrap();
        assert!(!silence.is_silent());
    }

    #[test]
    fn keys_count_as_an_unlock_only_without_a_deny_since_the_agent_was_empty() {
        let silence = Silence::new(&runtime(), UNIT);
        let before = silence.snapshot();

        silence.deny().unwrap();
        silence.note_keys(&before).unwrap();
        assert!(silence.is_silent());

        let after = silence.snapshot();

        // As when the clock was set back between the two.
        silence.deny().unwrap();
        at(
            &silence.marker,
            SystemTime::now() - Duration::from_secs(3600),
        );
        silence.note_keys(&after).unwrap();
        assert!(silence.is_silent());
        assert!(!silence.unlocked_since(&before));

        silence.note_keys(&silence.snapshot()).unwrap();
        assert!(!silence.is_silent());
        assert!(silence.unlocked_since(&before));
        assert!(!silence.unlocked_since(&silence.snapshot()));
    }

    #[test]
    fn keys_after_a_recorded_unlock_leave_a_newer_deny_of_another_session() {
        let runtime = runtime();
        let silence = Silence::new(&runtime, UNIT);
        let other = Silence::new(&runtime, "claude-jail-8");
        let empty = silence.snapshot();

        other.note_unlock().unwrap();
        at(&other.stamp, SystemTime::now() - Duration::from_secs(60));
        other.deny().unwrap();
        silence.note_keys(&empty).unwrap();
        assert!(other.is_silent());
    }

    #[test]
    fn a_deny_that_cannot_be_written_is_remembered_until_an_unlock() {
        let runtime = runtime();
        let (silence, other) = (Silence::new(&runtime, UNIT), Silence::new(&runtime, UNIT));
        let deny = || {
            assert!(silence.deny().is_err());
            // The stamp and the marker, no temporary file.
            assert_eq!(fs::read_dir(&silence.dir).unwrap().count(), 2);
            assert!(silence.is_silent() && !other.is_silent());
        };

        other.note_unlock().unwrap();
        at(&silence.stamp, SystemTime::now() - Duration::from_secs(60));
        fs::create_dir(&silence.marker).unwrap();

        let empty = silence.snapshot();

        deny();
        silence.note_keys(&empty).unwrap();
        assert!(silence.is_silent());
        silence.note_keys(&silence.snapshot()).unwrap();
        assert!(!silence.is_silent());

        at(&silence.stamp, SystemTime::now() - Duration::from_secs(60));
        deny();
        other.note_unlock().unwrap();
        assert!(!silence.is_silent());

        deny();
        silence.lock_unwritten().as_mut().unwrap().at -= LONGEST;
        assert!(!silence.is_silent());

        deny();
        fs::remove_dir(&silence.marker).unwrap();
        silence.deny().unwrap();
        fs::remove_file(&silence.marker).unwrap();
        assert!(!silence.is_silent());

        fs::create_dir(&silence.marker).unwrap();
        fs::remove_file(&silence.stamp).unwrap();
        fs::create_dir(&silence.stamp).unwrap();
        deny();
        assert!(silence.note_unlock().is_err());
        assert!(!silence.is_silent());
    }

    #[test]
    fn a_deny_ends_after_eight_hours() {
        let silence = Silence::new(&runtime(), UNIT);
        let ago = |hours: u64| SystemTime::now() - Duration::from_secs(hours * 60 * 60);

        silence.deny().unwrap();
        at(&silence.marker, ago(7));
        assert!(silence.is_silent());
        at(&silence.marker, ago(8));
        assert!(!silence.is_silent());
        at(&silence.marker, SystemTime::now() + Duration::from_secs(60));
        assert!(!silence.is_silent());
        silence.deny().unwrap();
        assert!(silence.is_silent());
    }

    #[test]
    fn a_marker_or_directory_that_is_not_the_helpers_own_counts_for_nothing() {
        let runtime = runtime();
        let silence = Silence::new(&runtime, UNIT);

        silence.deny().unwrap();
        fs::rename(&silence.marker, runtime.join("elsewhere")).unwrap();
        symlink(runtime.join("elsewhere"), &silence.marker).unwrap();
        assert!(!silence.is_silent());

        fs::remove_dir_all(&silence.dir).unwrap();
        symlink(&runtime, &silence.dir).unwrap();
        assert!(silence.deny().is_err());
        assert!(silence.note_unlock().is_err());
    }

    #[test]
    fn a_reader_never_sees_half_a_marker() {
        let runtime = runtime();
        let done = AtomicBool::new(false);
        let writer = Silence::new(&runtime, UNIT);

        writer.note_unlock().unwrap();
        writer.deny().unwrap();

        thread::scope(|s| {
            let reader = s.spawn(|| {
                let silence = Silence::new(&runtime, UNIT);
                let mut always = true;

                while !done.load(Ordering::SeqCst) {
                    always &= silence.is_silent();
                }

                always
            });

            for _ in 0..500 {
                writer.deny().unwrap();
            }

            done.store(true, Ordering::SeqCst);
            assert!(reader.join().unwrap());
        });
    }
}
