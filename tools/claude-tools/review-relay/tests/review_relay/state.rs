use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::time::{SystemTime, UNIX_EPOCH};

use test_support::{WAIT, wait_until};

use crate::container::Container;
use crate::fixture::{Host, ID, LABEL, Published, Relay};

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

#[test]
fn a_restart_keeps_the_reviews() {
    let mut review = Published::new(Container::plain("x"));
    let mode = fs::metadata(&review.host.state_file).unwrap().permissions();

    assert_eq!(mode.mode() & 0o777, 0o600);

    review.host.restart(|_| ());
    assert!(
        wait_until(|| review.frame("GET", "/", &[]).status == 200, WAIT),
        "{}",
        review.host.stderr.text()
    );
}

#[test]
fn only_valid_saved_reviews_are_loaded() {
    let relay = Relay::start();
    let now = now();
    let saved = |id: &str, port: u16, last_used: u64| {
        format!(r#"{{"id":"{id}","port":{port},"frame":null,"last_used":{last_used}}}"#)
    };
    let host = Host::start_with(&relay, "2000-3000", |file| {
        let reviews = [
            saved("0000000000000001", 2000, now),
            saved("0000000000000002", 1999, now),
            saved("0000000000000003", 2000, now - 25 * 60 * 60),
            saved("0000000000000004", 2000, u64::MAX),
        ];

        fs::write(file, format!("[{}]", reviews.join(","))).unwrap();
    });

    assert!(host.stderr.text().contains("0000000000000002"));

    let state = host.state();

    for (id, kept) in [(1, true), (2, false), (3, false), (4, true)] {
        assert_eq!(state.contains(&format!("{id:016x}")), kept, "{state}");
    }

    assert!(!state.contains(&u64::MAX.to_string()), "{state}");
}

#[test]
fn a_corrupt_state_file_does_not_stop_the_service() {
    let container = Container::plain("x");
    let relay = Relay::start();

    for content in [
        "",
        "{",
        r#"[{"id":"x","port":2000,"frame":null,"last_used":0}]"#,
        r#"[{"id":"0123456789abcdef","port":2000,"frame":"0123456789abcdef0","last_used":0}]"#,
    ] {
        let host = Host::start_with(&relay, "1024-65535", |file| {
            fs::write(file, content).unwrap();
        });
        let log = host.stderr.text();

        assert!(log.contains("reading the state file"), "{log}");
        assert!(!log.contains("0123456789abcdef0"), "{log}");
        assert_eq!(host.put(ID, container.port, Some(LABEL)), 200);
        assert_eq!(host.delete(ID), 204);
    }
}

#[test]
fn a_renewal_on_the_same_port_is_saved() {
    let review = Published::new(Container::plain("x"));

    fs::remove_file(&review.host.state_file).unwrap();
    assert_eq!(review.host.put(ID, review.container.port, Some(LABEL)), 200);
    assert!(review.host.state().contains(ID));
}

#[test]
fn a_removal_that_is_not_saved_is_reported() {
    let review = Published::new(Container::plain("x"));
    let blocker = review.host.state_file.with_extension("new");

    fs::create_dir(&blocker).unwrap();
    assert_eq!(review.host.delete(ID), 500);
    assert_eq!(review.host.delete(ID), 500);

    fs::remove_dir(&blocker).unwrap();
    assert_eq!(review.host.delete(ID), 204);
    assert!(!review.host.state().contains(ID));
}

#[test]
fn reviews_without_a_container_make_room_for_a_new_one() {
    let container = Container::plain("x");
    let relay = Relay::start();
    let host = Host::start_with(&relay, "1024-65535", |file| {
        // Below the ports that the system gives out, so that nothing listens there.
        let saved: Vec<String> = (0..16)
            .map(|n| {
                let now = now();

                format!(r#"{{"id":"{n:016x}","port":2000,"frame":null,"last_used":{now}}}"#)
            })
            .collect();

        fs::write(file, format!("[{}]", saved.join(","))).unwrap();
    });

    // Without its slash a path is answered by the relay itself, so the reviews stay.
    let known = |n| {
        relay
            .shell
            .request("GET", &format!("/{n:016x}"), &[], "")
            .status
            == 307
    };

    assert!(wait_until(|| (0..16).all(known), WAIT));
    assert_eq!(host.put(ID, container.port, None), 200);

    let state = host.state();

    assert!(state.contains(ID) && !state.contains("2000"), "{state}");
}
