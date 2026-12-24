//! Jail units as `systemctl show` prints them.

use std::sync::atomic::{AtomicUsize, Ordering};

/// A jail unit as `systemctl show` prints it, under an Id no other call gives; units join
/// with a blank line between them.
pub(crate) fn block(binds: &str) -> String {
    static ID: AtomicUsize = AtomicUsize::new(1);

    format!(
        "Id=claude-jail-{}.service\nBindPaths={binds}\n",
        ID.fetch_add(1, Ordering::SeqCst)
    )
}

pub(crate) fn unit(repo: &str) -> String {
    block(&format!("/nix/store:/nix/store:rbind -{repo}:{repo}:rbind"))
}

/// A jail unit as a child's jail shows it: its repository and its out directory bound.
pub(crate) fn session_unit(repo: &str, out: &str) -> String {
    block(&format!(
        "/nix/store:/nix/store:rbind {repo}:{repo}:rbind {out}:{out}:rbind"
    ))
}
