use std::io::Read;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::thread;
use std::time::{Duration, Instant, UNIX_EPOCH};

use test_support::wait_until;

use crate::fixture::{
    Filter, IDENTITIES_ANSWER, SIGN_RESPONSE, UNIT, git_signature, listing, string,
};

fn read_reply(conn: &mut UnixStream) -> Vec<u8> {
    let mut head = [0; 4];

    conn.read_exact(&mut head).unwrap();

    let mut body = vec![0; u32::from_be_bytes(head) as usize];

    conn.read_exact(&mut body).unwrap();

    body
}

#[test]
fn requests_share_one_connection() {
    let f = Filter::start("auto");
    let reply = f.exchange(&[string(&[11]), string(&git_signature())].concat());
    let first = u32::from_be_bytes(reply[..4].try_into().unwrap()) as usize;
    let second = u32::from_be_bytes(reply[4 + first..8 + first].try_into().unwrap()) as usize;

    assert_eq!(reply[4], IDENTITIES_ANSWER);
    assert_eq!(reply[8 + first], SIGN_RESPONSE);
    assert_eq!(reply.len(), 8 + first + second);
}

#[test]
fn identities_pass() {
    let f = Filter::start("confirm");

    assert_eq!(f.request(&[11]), IDENTITIES_ANSWER);
    assert_eq!(f.take_seen(), [[11]]);
    assert!(f.zenity.prompts().is_empty());
    assert!(f.log.last_log(&format!("{UNIT} identities - - allowed")));
}

#[test]
fn locked_listing_starts_the_unlock_program_once_and_returns_the_stable_keys() {
    let f = Filter::start_unlocking("45");
    let identities = format!("{UNIT} identities - - allowed");

    f.set_keys(&[0]);

    let sent = Instant::now();
    let mut first = f.send_listing();

    assert!(f.log.logged(&format!("{UNIT} unlock - - launched")));
    assert!(wait_until(|| f.launches() == ["0"], 5));

    let mut second = f.send_listing();

    assert!(wait_until(
        || f.log
            .lines()
            .iter()
            .filter(|line| **line == identities)
            .count()
            == 2,
        5
    ));
    // The second listing has to reach the upstream while the agent is still empty. The first
    // relays once and then polls at most once a second, so any listing beyond that is the second's.
    assert!(wait_until(
        || f.seen_count() > 1 + sent.elapsed().as_secs() as usize,
        10
    ));
    // An agent that receives its keys one after another is answered once it holds them all.
    f.set_keys(&[1, 2]);

    assert_eq!(read_reply(&mut first), listing(2));
    assert_eq!(read_reply(&mut second), listing(2));
    assert_eq!(f.launches(), ["0"]);
    assert!(f.log.logged(&format!("{UNIT} unlock - - key-seen")));
    assert!(f.zenity.prompts().is_empty());
}

#[test]
fn unlock_gives_up_at_the_deadline_until_keys_are_seen_again() {
    let f = Filter::start_unlocking("2");

    f.set_keys(&[0]);

    assert_eq!(read_reply(&mut f.send_listing()), listing(0));
    assert!(f.log.last_log(&format!("{UNIT} unlock - - deadline")));
    assert!(wait_until(|| f.launches() == ["0"], 5));

    f.take_seen();

    let started = Instant::now();

    assert_eq!(read_reply(&mut f.send_listing()), listing(0));
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(f.take_seen(), [[11]]);
    assert_eq!(f.launches(), ["0"]);

    f.set_keys(&[1]);
    assert_eq!(read_reply(&mut f.send_listing()), listing(1));
    f.set_keys(&[0]);

    let mut relocked = f.send_listing();

    assert!(wait_until(|| f.launches() == ["0", "0"], 5));
    assert_eq!(read_reply(&mut relocked), listing(0));
}

#[test]
fn listing_after_an_abandoned_expired_wait_starts_the_unlock_program_again() {
    let f = Filter::start_unlocking("3");

    f.set_keys(&[0]);

    let abandoned = f.send_listing();

    assert!(f.log.logged(&format!("{UNIT} unlock - - launched")));
    abandoned.shutdown(Shutdown::Both).unwrap();
    drop(abandoned);
    assert!(wait_until(|| f.launches() == ["0"], 5));
    thread::sleep(Duration::from_millis(3500));

    let _next = f.send_listing();

    assert!(wait_until(|| f.launches() == ["0", "0"], 5));
}

#[test]
fn listing_right_after_the_deadline_ends_a_wait_that_still_has_a_caller() {
    let f = Filter::start_unlocking("3");
    let deadline = format!("{UNIT} unlock - - deadline");

    f.set_keys(&[0]);

    let sent = Instant::now();
    let first = f.send_listing();

    assert!(f.log.logged(&format!("{UNIT} unlock - - launched")));

    let expired = Instant::now() + Duration::from_secs(3);

    assert!(wait_until(|| f.launches() == ["0"], 5));

    // The first caller polls right at the deadline and the second half a second after it, which
    // leaves that long for the last listing. On a slow machine the second caller may end the wait
    // first, and the test then passes without having hit the gap.
    thread::sleep(Duration::from_millis(500));

    let mut second = f.send_listing();

    // The first relays once and then polls at most once a second, so two listings beyond that
    // show that the second caller waits. Not asserted, since the wait may already be over.
    wait_until(
        || f.seen_count() > 2 + sent.elapsed().as_secs() as usize,
        10,
    );
    first.shutdown(Shutdown::Both).unwrap();
    drop(first);
    thread::sleep(expired.saturating_duration_since(Instant::now()));

    let mut late = f.send_listing();

    assert_eq!(read_reply(&mut late), listing(0));
    assert_eq!(read_reply(&mut second), listing(0));
    assert_eq!(f.launches(), ["0"]);
    assert!(f.log.logged(&deadline));
    assert_eq!(
        f.log
            .lines()
            .iter()
            .filter(|line| **line == deadline)
            .count(),
        1
    );
}

#[test]
fn unlock_program_gets_the_deadline_and_only_the_allowed_environment() {
    let allowed = [
        ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/bus"),
        ("DISPLAY", ":7"),
        ("GNUPGHOME", "/home/test/gnupg"),
        ("HOME", "/home/test"),
        ("LANG", "C.UTF-8"),
        ("USER", "test"),
        ("WAYLAND_DISPLAY", "wayland-7"),
        ("XAUTHORITY", "/run/xauthority"),
        ("XDG_CACHE_HOME", "/home/test/cache"),
        ("XDG_CONFIG_HOME", "/home/test/config"),
        ("XDG_DATA_HOME", "/home/test/data"),
        ("XDG_RUNTIME_DIR", "/run/test"),
    ];
    let f = Filter::spawn("confirm", "/repo", Some("45"), |command, _, _| {
        command
            .envs(allowed)
            .env("PATH", "/repo/bin")
            .env("BASH_ENV", "/repo/env.sh")
            .env("CLAUDE_UNLOCK_UNTIL", "1");
    });
    let deadline = || UNIX_EPOCH.elapsed().unwrap().as_secs() + 45;

    f.set_keys(&[0]);

    let earliest = deadline();
    let _conn = f.send_listing();

    assert!(wait_until(|| f.launches() == ["0"], 5));

    let latest = deadline();
    let (until, passed): (Vec<String>, Vec<String>) = f
        .launch_env()
        .into_iter()
        .partition(|var| var.starts_with("CLAUDE_UNLOCK_UNTIL="));

    assert_eq!(
        passed,
        allowed.map(|(name, value)| format!("{name}={value}"))
    );
    assert_eq!(until.len(), 1);

    let until: u64 = until[0]["CLAUDE_UNLOCK_UNTIL=".len()..].parse().unwrap();

    assert!(
        (earliest..=latest).contains(&until),
        "{until} not in {earliest}..={latest}"
    );
}

#[test]
fn closed_client_ends_its_wait() {
    let f = Filter::start_unlocking("45");

    f.set_keys(&[0]);

    let conn = f.send_listing();

    assert!(wait_until(|| f.launches() == ["0"], 5));
    conn.shutdown(Shutdown::Both).unwrap();
    drop(conn);

    // A poll already under way may still land, so the wait has ended once no poll arrives for
    // well over the 1 s poll period.
    let mut count = f.seen_count();
    let mut since = Instant::now();

    assert!(wait_until(
        || {
            let now = f.seen_count();

            if now != count {
                count = now;
                since = Instant::now();
            }

            since.elapsed() >= Duration::from_millis(2500)
        },
        10
    ));
    thread::sleep(Duration::from_millis(1500));
    assert_eq!(f.seen_count(), count);
}

#[test]
fn empty_listing_passes_at_once_without_unlock() {
    let f = Filter::start("confirm");

    f.set_keys(&[0]);

    assert_eq!(read_reply(&mut f.send_listing()), listing(0));
    assert_eq!(f.take_seen(), [[11]]);
    assert!(f.log.last_log(&format!("{UNIT} identities - - allowed")));
}

#[test]
fn listing_with_keys_never_starts_the_unlock_program() {
    let f = Filter::start_unlocking("45");

    assert_eq!(read_reply(&mut f.send_listing()), listing(1));
    assert_eq!(f.take_seen(), [[11]]);
    assert!(!wait_until(|| !f.launches().is_empty(), 1));
    assert!(f.log.last_log(&format!("{UNIT} identities - - allowed")));
}
