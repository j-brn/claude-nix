use std::io::Read;
use std::time::{Duration, Instant};

use test_support::{WAIT, connect, wait_until};

use crate::container::Container;
use crate::fixture::{Host, ID, LABEL, Published, Relay};

const OTHER_LABEL: &str = "fedcba9876543210fedcba9876543210";

#[test]
fn a_registration_needs_the_host_the_bearer_and_valid_content() {
    let relay = Relay::start();
    let host = Host::start_with(&relay, "2000-3000", |_| ());
    let named = format!("localhost:{}", host.port);
    let body = r#"{"port":2000}"#;

    for (id, headers, body, status) in [
        (ID, vec![("Host", named.as_str())], body, 403),
        (ID, vec![("Host", "127.0.0.1")], body, 403),
        (ID, vec![("Authorization", "")], body, 401),
        (ID, vec![("Authorization", "Bearer x")], body, 401),
        ("0123456789ABCDEF", vec![], body, 400),
        (ID, vec![], r#"{"port":1999}"#, 400),
        (ID, vec![], r#"{"port":3001}"#, 400),
        (ID, vec![], r#"{"port":2000,"frame":"x"}"#, 400),
        (ID, vec![], r#"{"port":2000,"x":1}"#, 400),
        (ID, vec![], "{", 400),
        (ID, vec![], &" ".repeat(2000), 413),
    ] {
        for method in ["PUT", "DELETE"] {
            if method == "PUT" || matches!(status, 401 | 403) {
                let reply = host.control(method, id, &headers, body);

                assert_eq!(reply.status, status, "{method} {id} {headers:?} {body}");
            }
        }
    }

    assert_eq!(host.state(), "");
}

#[test]
fn a_registration_is_answered_as_soon_as_the_review_is_reachable() {
    let review = Published::new(Container::plain("the first"));
    let second = Container::plain("the second");
    let start = Instant::now();

    assert_eq!(review.host.put(ID, second.port, Some(LABEL)), 200);
    assert!(start.elapsed() < Duration::from_secs(4));
    assert_eq!(review.shell("GET", "/", &[], "").body, "the second");
    assert_eq!(review.host.put(ID, second.port, Some(OTHER_LABEL)), 409);
    assert_eq!(review.host.put(ID, second.port, None), 409);
}

#[test]
fn a_registration_that_the_relay_never_took_is_forgotten() {
    let container = Container::plain("x");
    let mut relay = Relay::start();
    let host = Host::start(&relay);

    relay.stop();
    assert_eq!(host.put(ID, container.port, None), 503);
    assert_eq!(host.state(), "[]");
}

#[test]
fn a_review_outlives_a_failed_renewal() {
    let mut review = Published::new(Container::plain("x"));

    review.relay.stop();
    assert!(wait_until(
        || review.host.put(ID, review.container.port, Some(LABEL)) == 503,
        WAIT
    ));
    assert!(review.host.state().contains(ID));

    review.relay.start_again();
    assert_eq!(review.host.put(ID, review.container.port, Some(LABEL)), 200);
    assert_eq!(review.shell("GET", "/", &[], "").status, 200);
}

#[test]
fn a_deleted_review_is_no_longer_reachable() {
    let review = Published::new(Container::plain("x"));

    assert_eq!(review.host.delete(ID), 204);
    assert_eq!(review.host.delete(ID), 204);
    assert_eq!(review.shell("GET", "/", &[], "").status, 503);
    assert_eq!(review.host.state(), "[]");
    assert!(
        wait_until(|| review.shell("GET", "/", &[], "").status == 404, 30),
        "the review is still registered"
    );
    assert!(review.container.seen().is_empty());
}

#[test]
fn a_review_ends_with_its_container() {
    let review = Published::new(Container::plain("x"));

    review.container.stop();
    assert_eq!(review.shell("GET", "/", &[], "").status, 503);
    assert!(wait_until(|| review.host.state() == "[]", WAIT));
}

#[test]
fn a_machine_registers_at_most_16_reviews() {
    let container = Container::plain("x");
    let relay = Relay::start();
    let host = Host::start(&relay);

    for n in 0..16 {
        assert_eq!(host.put(&format!("{n:016x}"), container.port, None), 200);
    }

    assert_eq!(host.put(ID, container.port, None), 429);
    assert_eq!(host.put(&format!("{:016x}", 3), container.port, None), 200);
    assert_eq!(host.delete(&format!("{:016x}", 3)), 204);
    assert_eq!(host.put(ID, container.port, None), 200);
}

#[test]
fn a_silent_connection_is_closed_soon() {
    let relay = Relay::start();
    let host = Host::start(&relay);
    let mut conn = connect(host.port);
    let start = Instant::now();

    // Whether the close comes with an answer does not matter.
    let _ = conn.read_to_end(&mut Vec::new());
    assert!(start.elapsed() < Duration::from_secs(8));
}
