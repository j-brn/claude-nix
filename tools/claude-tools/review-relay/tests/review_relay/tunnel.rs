use std::io::{BufReader, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use test_support::{WAIT, connect, read_head, wait_until};

use crate::container::{Container, read_request, reply};
use crate::fixture::{ACK, ID, LABEL, Published, Relay, dial, token};

const OTHER_ID: &str = "fedcba9876543210";
const OTHER_LABEL: &str = "fedcba9876543210fedcba9876543210";

#[test]
fn a_tunnel_needs_a_known_token() {
    let relay = Relay::start();
    let known = format!("Bearer {}", token("one"));
    let path = format!("/_tunnel/{ID}");

    for authorization in ["", "Bearer", "Bearer x", &known.replace("Bearer", "Basic")] {
        let headers = [
            ("Authorization", authorization),
            ("Connection", "upgrade"),
            ("Upgrade", "review-tunnel"),
        ];

        assert_eq!(dial(relay.tunnel, &path, &headers).0, 401);
    }

    let without_upgrade = [("Authorization", known.as_str())];

    assert_eq!(dial(relay.tunnel, &path, &without_upgrade).0, 426);
    assert_eq!(relay.dial("one", "0123", None).0, 400);
    assert_eq!(relay.dial("one", ID, Some(ID)).0, 400);
    assert_eq!(relay.dial("one", ID, None).0, 101);
}

#[test]
fn the_answer_to_an_upgrade_names_nothing_but_the_upgrade() {
    let relay = Relay::start();
    let mut conn = connect(relay.tunnel);

    write!(
        conn,
        "GET /_tunnel/{ID} HTTP/1.1\r\nAuthorization: Bearer {}\r\n\
        Connection: upgrade\r\nUpgrade: review-tunnel\r\n\r\n",
        token("one")
    )
    .unwrap();

    let (status, mut headers) = read_head(&mut BufReader::new(conn)).unwrap();

    headers.remove("date");
    assert_eq!(status, "HTTP/1.1 101 Switching Protocols");
    assert_eq!(
        headers.into_iter().collect::<Vec<_>>(),
        [("connection", "upgrade"), ("upgrade", "review-tunnel")]
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
    );
}

#[test]
fn a_review_belongs_to_the_machine_that_registered_it() {
    let relay = Relay::start();
    let (status, _open) = relay.dial("one", ID, Some(LABEL));

    assert_eq!(status, 101);
    assert_eq!(relay.dial("two", ID, Some(LABEL)).0, 409);
    assert_eq!(relay.dial("two", OTHER_ID, Some(LABEL)).0, 409);
    assert_eq!(relay.dial("one", ID, Some(OTHER_LABEL)).0, 409);
    assert_eq!(relay.dial("one", ID, None).0, 409);
    assert_eq!(relay.dial("two", OTHER_ID, Some(OTHER_LABEL)).0, 101);
}

#[test]
fn a_machine_has_at_most_16_reviews_of_32_connections() {
    let relay = Relay::start();
    let mut open = Vec::new();

    for n in 0..16 {
        let (status, conn) = relay.dial("one", &format!("{n:016x}"), None);

        assert_eq!(status, 101);
        open.push(conn);
    }

    assert_eq!(relay.dial("one", &format!("{:016x}", 16), None).0, 429);
    assert_eq!(relay.dial("two", &format!("{:016x}", 16), None).0, 101);

    for _ in 1..32 {
        let (status, conn) = relay.dial("one", &format!("{:016x}", 0), None);

        assert_eq!(status, 101);
        open.push(conn);
    }

    assert_eq!(relay.dial("one", &format!("{:016x}", 0), None).0, 429);

    open.pop();
    assert!(
        wait_until(
            || relay.dial("one", &format!("{:016x}", 0), None).0 == 101,
            WAIT
        ),
        "a closed connection still counts"
    );
}

#[test]
fn without_a_connection_a_review_is_unavailable_and_then_gone() {
    let relay = Relay::start();
    let path = format!("/{ID}/");
    let (status, conn) = relay.dial("one", ID, None);
    let start = Instant::now();

    assert_eq!(status, 101);
    drop(conn);

    let reply = relay.shell.request("GET", &path, &[], "");

    assert_eq!(reply.status, 503);
    assert_eq!(
        reply.header("content-type"),
        Some("text/plain; charset=utf-8")
    );
    assert!(start.elapsed() < Duration::from_secs(10));
    assert!(
        wait_until(
            || relay.shell.request("GET", &path, &[], "").status == 404,
            WAIT
        ),
        "the review is still registered"
    );
    assert_eq!(relay.dial("two", ID, None).0, 409);
    assert_eq!(relay.dial("one", ID, None).0, 101);
}

#[test]
fn a_dead_connection_does_not_lose_a_post() {
    let relay = Relay::start();
    let tried = AtomicBool::new(false);

    thread::scope(|scope| {
        let hosts = [(); 2].map(|()| {
            let (status, mut conn) = relay.dial("one", ID, None);
            let tried = &tried;

            assert_eq!(status, 101);
            scope.spawn(move || {
                let mut open = [0];
                let mut rest = Vec::new();

                conn.read_exact(&mut open).unwrap();

                if !tried.swap(true, Ordering::SeqCst) {
                    // Whichever is asked first does not answer, and must see nothing more.
                    conn.read_to_end(&mut rest).unwrap();
                    return (rest.len(), String::new());
                }

                conn.write_all(&[ACK]).unwrap();

                let request = read_request(&conn).unwrap();

                reply(&mut conn, "", "got it");

                (0, request.body)
            })
        });
        let answer = relay
            .shell
            .request("POST", &format!("/{ID}/verdict"), &[], "approved");
        let mut received = hosts.map(|host| host.join().unwrap());

        received.sort();
        assert_eq!((answer.status, answer.body.as_str()), (200, "got it"));
        assert_eq!(received, [(0, String::new()), (0, "approved".to_owned())]);
    });
}

#[test]
fn a_connection_that_speaks_unasked_is_dropped() {
    let relay = Relay::start();
    let (_, mut conn) = relay.dial("one", ID, None);

    conn.write_all(b"x").unwrap();
    assert_eq!(conn.read(&mut [0]).unwrap_or(0), 0);
}

#[test]
fn a_machine_reconnects_after_a_restart_of_the_relay() {
    let mut review = Published::new(Container::plain("x"));

    review.relay.stop();
    review.relay.start_again();
    assert!(
        wait_until(|| review.shell("GET", "/", &[], "").status == 200, WAIT),
        "{}",
        review.host.stderr.text()
    );
}
