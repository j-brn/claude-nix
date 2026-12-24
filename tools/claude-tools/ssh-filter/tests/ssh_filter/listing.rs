use std::io::Read;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::thread;
use std::time::{Duration, Instant};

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
