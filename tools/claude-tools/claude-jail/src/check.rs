//! The jail's first command: confirms each bind mount shows the object the launcher held, then
//! runs the rest of the command line.

use std::ffi::{OsStr, OsString};
use std::mem;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{self, Command};
use std::{fs, io};

use anyhow::{Context, ensure};
use nix::libc;
use nix::mount::{MsFlags, mount};
use nix::sched::{CloneFlags, unshare};
use nix::unistd::{getegid, geteuid};

use crate::exit::{fail, fatal};
use crate::held::open_path;

pub(crate) fn main(args: &[OsString]) -> ! {
    let (mounts, command) = args[1..]
        .iter()
        .position(|arg| arg == "--")
        .map_or((&[][..], &[][..]), |end| (&args[1..=end], &args[end + 2..]));
    let mounts: Option<Vec<_>> = mounts.iter().map(|arg| parse(arg)).collect();
    let (Some(mounts), Some((program, args))) = (mounts, command.split_first()) else {
        fail("usage: claude-jail check DEV:INO:PATH... -- COMMAND [ARG...]");
    };

    let mut seen: Vec<(u64, &Path)> = Vec::new();

    for (dev, ino, path) in &mounts {
        let Some(id) = mount_id(*dev, *ino, path) else {
            fatal(&format!(
                "the jail's mount at {path:?} is not what the launcher checked; the path was \
                 replaced during the launch."
            ));
        };

        // One mount could satisfy both triples and leave another bind unchecked.
        if let Some((_, earlier)) = seen.iter().find(|(other, _)| *other == id) {
            fatal(&format!(
                "the jail has one mount for {earlier:?} and {path:?}; each must be its own mount."
            ));
        }

        seen.push((id, path));
    }

    if let Err(e) = private_pts() {
        fatal(&format!("the jail could not get its own /dev/pts: {e:#}"));
    }

    let e = Command::new(program).args(args).exec();

    eprintln!("claude-jail: {}: {e}", Path::new(program).display());
    process::exit(127);
}

// The unit's devpts is the host's, which holds the user's other terminals.
fn private_pts() -> anyhow::Result<()> {
    let (uid, gid) = (geteuid(), getegid());

    // Only a non-root exec drops the capabilities unshare gives; with them the payload could
    // unmount the new devpts and uncover the host's.
    ensure!(!uid.is_root(), "the jail must not run as root");
    unshare(CloneFlags::CLONE_NEWUSER | CloneFlags::CLONE_NEWNS).context("unshare")?;
    fs::write("/proc/self/setgroups", "deny").context("setgroups")?;
    fs::write("/proc/self/uid_map", format!("{uid} {uid} 1")).context("uid_map")?;
    fs::write("/proc/self/gid_map", format!("{gid} {gid} 1")).context("gid_map")?;
    mount(
        Some("devpts"),
        "/dev/pts",
        Some("devpts"),
        MsFlags::MS_NOSUID | MsFlags::MS_NOEXEC,
        Some("newinstance,ptmxmode=0666,mode=620"),
    )
    .context("mount devpts")?;

    if !fs::canonicalize("/dev/ptmx").is_ok_and(|ptmx| ptmx == Path::new("/dev/pts/ptmx")) {
        mount(
            Some("/dev/pts/ptmx"),
            "/dev/ptmx",
            None::<&str>,
            MsFlags::MS_BIND,
            None::<&str>,
        )
        .context("bind /dev/ptmx")?;
    }

    let entries = fs::read_dir("/dev/pts")
        .and_then(|dir| {
            dir.map(|entry| entry.map(|entry| entry.file_name()))
                .collect::<io::Result<Vec<_>>>()
        })
        .context("list /dev/pts")?;

    ensure!(entries == ["ptmx"], "/dev/pts holds {entries:?}");

    Ok(())
}

fn parse(arg: &OsStr) -> Option<(u64, u64, PathBuf)> {
    let mut parts = arg.as_bytes().splitn(3, |&byte| byte == b':');
    let mut number = || std::str::from_utf8(parts.next()?).ok()?.parse().ok();
    let (dev, ino) = (number()?, number()?);

    Some((dev, ino, OsStr::from_bytes(parts.next()?).into()))
}

// The fd itself must be the mount root: systemd follows a symlink swapped in, after which an
// enclosing mount can show the original inode, or the path and its parent lie in different mounts.
fn mount_id(dev: u64, ino: u64, path: &Path) -> Option<u64> {
    let file = open_path(path)?;
    // SAFETY: statx is plain data, for which all zeroes is a valid value.
    let mut stx: libc::statx = unsafe { mem::zeroed() };
    // SAFETY: statx writes only into `stx`, which outlives the call, and reads the empty C string.
    let stated = unsafe {
        libc::statx(
            file.as_raw_fd(),
            c"".as_ptr(),
            libc::AT_EMPTY_PATH,
            libc::STATX_MNT_ID,
            &mut stx,
        )
    } == 0;
    let root = libc::STATX_ATTR_MOUNT_ROOT as u64;

    let is_expected = stated
        && stx.stx_mask & libc::STATX_MNT_ID != 0
        && stx.stx_attributes_mask & root != 0
        && stx.stx_attributes & root != 0
        && file.metadata().is_ok_and(|meta| {
            // A second link made after the launcher's check would still let the jail write the file.
            meta.dev() == dev && meta.ino() == ino && (meta.is_dir() || meta.nlink() == 1)
        });

    is_expected.then_some(stx.stx_mnt_id)
}
