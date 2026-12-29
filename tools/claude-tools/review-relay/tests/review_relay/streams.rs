use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddrV4, TcpListener, TcpStream};
use std::os::fd::AsRawFd;
use std::sync::mpsc;
use std::time::Duration;
use std::{iter, thread};

use nix::sys::socket::{
    AddressFamily, SockFlag, SockType, SockaddrIn, connect as connect_socket, setsockopt, socket,
    sockopt,
};
use test_support::{WAIT, connect, read_head, wait_until};

use crate::container::{Container, read_request, reply};
use crate::fixture::{ACK, Host, ID, LABEL, Published, Relay};

/// The most requests of browsers to a machine.
const MAX_REQUESTS: usize = 256;
const STREAM_HEAD: &str = "HTTP/1.1 200 OK\r\nReview-Id: 0123456789abcdef\r\n\
    Content-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n";

#[test]
fn an_event_arrives_before_the_response_ends() {
    let (end, ended) = mpsc::channel::<()>();
    let ended = std::sync::Mutex::new(ended);
    let review = Published::new(Container::start(move |_, conn| {
        write!(conn, "{STREAM_HEAD}7\r\ndata: 1\r\n").unwrap();
        ended.lock().unwrap().recv().unwrap();
        write!(conn, "7\r\ndata: 2\r\n0\r\n\r\n").unwrap();
    }));
    let mut conn = connect(review.relay.shell.port);

    write!(
        conn,
        "GET /{ID}/events HTTP/1.1\r\nConnection: close\r\n\r\n"
    )
    .unwrap();

    let mut reader = BufReader::new(conn);
    let (status, headers) = read_head(&mut reader).unwrap();
    let mut first = String::new();
    let mut rest = String::new();

    reader.read_line(&mut first).unwrap();
    reader.read_line(&mut first).unwrap();
    assert_eq!(status, "HTTP/1.1 200 OK");
    assert_eq!(headers["content-type"], "text/event-stream");
    assert_eq!(first, "7\r\ndata: 1\r\n");

    end.send(()).unwrap();
    reader.read_to_string(&mut rest).unwrap();
    assert_eq!(rest, "7\r\ndata: 2\r\n0\r\n\r\n");
}

#[test]
fn a_slow_reader_gets_the_whole_response_after_the_review_ended() {
    let line = "0123456789abcdef\n".repeat(4 << 10);
    let expected = line.clone();
    let (exit, exited) = mpsc::channel();
    let review = Published::new(Container::start(move |_, conn| {
        let mut written = 0;

        write!(conn, "HTTP/1.1 200 OK\r\nReview-Id: {ID}\r\n\r\n").unwrap();
        conn.set_write_timeout(Some(Duration::from_millis(500)))
            .unwrap();

        // Until every buffer on the way to the browser is full, the container's own included.
        while let Ok(n) = conn.write(&line.as_bytes()[written % line.len()..]) {
            written += n;
        }

        conn.shutdown(Shutdown::Both).unwrap();
        exit.send(written).unwrap();
    }));
    let mut conn = connect(review.relay.shell.port);

    // In HTTP/1.0 the body comes without chunks.
    write!(
        conn,
        "POST /{ID}/finish HTTP/1.0\r\nContent-Length: 4\r\n\r\nsent"
    )
    .unwrap();

    let written = exited.recv().unwrap();

    review.container.stop();
    assert_eq!(review.host.delete(ID), 204);

    let mut reader = BufReader::new(conn);
    let (status, _) = read_head(&mut reader).unwrap();
    let mut received = 0;
    let mut part = vec![0; expected.len()];

    assert_eq!(status.split(' ').nth(1), Some("200"));

    loop {
        let n = reader.read(&mut part[received % expected.len()..]).unwrap();

        if n == 0 {
            break;
        }

        let at = received % expected.len();

        assert!(part[at..at + n] == expected.as_bytes()[at..at + n]);
        received += n;
        thread::sleep(Duration::from_millis(2));
    }

    assert_eq!(received, written);
}

/// Connects to `port` on localhost with a receive buffer that does not depend on the system.
fn connect_small(port: u16) -> TcpStream {
    let socket = socket(
        AddressFamily::Inet,
        SockType::Stream,
        SockFlag::SOCK_CLOEXEC,
        None,
    )
    .unwrap();
    let address = SockaddrIn::from(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port));

    setsockopt(&socket, sockopt::RcvBuf, &(16 << 10)).unwrap();
    connect_socket(socket.as_raw_fd(), &address).unwrap();

    let conn = TcpStream::from(socket);

    conn.set_read_timeout(Some(Duration::from_secs(WAIT)))
        .unwrap();
    conn
}

/// Answers a request for the review `id` with `body` as the host and the container of `machine`.
/// Returns the browser's connection, or `None` when the relay does not pass the request on or
/// does not take the whole response.
fn answered(relay: &Relay, machine: &str, id: &str, body: &str) -> Option<TcpStream> {
    let (status, mut host) = relay.dial(machine, id, None);
    let mut browser = connect_small(relay.shell.port);

    assert_eq!(status, 101);
    write!(browser, "GET /{id}/ HTTP/1.1\r\n\r\n").unwrap();
    host.read_exact(&mut [0]).ok()?;
    host.write_all(&[ACK]).unwrap();
    read_request(&host)?;
    write!(
        host,
        "HTTP/1.1 200 OK\r\nReview-Id: {id}\r\nContent-Length: {}\r\n\r\n",
        body.len()
    )
    .unwrap();
    host.set_write_timeout(Some(Duration::from_secs(WAIT)))
        .unwrap();
    host.write_all(body.as_bytes()).ok()?;

    // The relay closes a connection once it has the whole response.
    matches!(host.read(&mut [0]), Ok(0)).then_some(browser)
}

#[test]
fn responses_that_nobody_reads_count_after_their_container_has_finished() {
    let relay = Relay::start();
    // More than the kernel's buffers for the browser hold, and less than fills the relay's as well.
    let body = "x".repeat(168 << 10);
    let unread: Vec<_> = (0..MAX_REQUESTS)
        .map(|_| answered(&relay, "one", ID, &body).unwrap())
        .collect();

    let (status, mut spare) = relay.dial("one", ID, None);
    let refused = relay.shell.request("GET", &format!("/{ID}/"), &[], "");

    assert_eq!((status, refused.status), (101, 503));
    spare.set_nonblocking(true).unwrap();
    assert!(
        spare.read(&mut [0]).is_err(),
        "the relay asked the machine for a connection"
    );
    drop(spare);

    let other = answered(&relay, "two", "fedcba9876543210", "x").unwrap();

    assert_eq!(
        read_head(&mut BufReader::new(other)).unwrap().0,
        "HTTP/1.1 200 OK"
    );

    drop(unread);
    assert!(
        wait_until(|| answered(&relay, "one", ID, "x").is_some(), WAIT),
        "browsers that left still count"
    );
}

#[test]
fn a_browser_that_leaves_frees_the_container() {
    let (left, leaving) = mpsc::channel();
    let review = Published::new(Container::start(move |request, conn| {
        if request.line.contains("/events") {
            // One write: a chunk that arrives after the close would make it a reset.
            conn.write_all(format!("{STREAM_HEAD}7\r\ndata: 1\r\n").as_bytes())
                .unwrap();
        }

        // Without a close from the relay this fails after the read timeout.
        conn.set_read_timeout(Some(Duration::from_secs(WAIT)))
            .unwrap();
        left.send(matches!(conn.read(&mut [0]), Ok(0))).unwrap();
    }));

    for (path, answered) in [
        (format!("/{ID}/events"), true),
        (format!("/{ID}/silent"), false),
    ] {
        let mut conn = connect(review.relay.shell.port);

        write!(conn, "GET {path} HTTP/1.1\r\n\r\n").unwrap();

        if answered {
            read_head(&mut BufReader::new(&conn)).unwrap();
        } else {
            assert!(wait_until(|| review.container.seen().len() == 2, WAIT));
        }

        drop(conn);
        assert!(
            leaving.recv_timeout(Duration::from_secs(WAIT)).unwrap(),
            "{path}"
        );
    }
}

#[test]
fn a_request_body_is_streamed() {
    let relay = Relay::start();
    let host = Host::start(&relay);
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut browser = connect(relay.shell.port);
    let mut answers = BufReader::new(browser.try_clone().unwrap());
    let mut half = [0; 5];

    assert_eq!(host.put(ID, port, None), 200);
    write!(
        browser,
        "POST /{ID}/ HTTP/1.1\r\nContent-Length: 10\r\nExpect: 100-continue\r\n\r\n"
    )
    .unwrap();
    assert_eq!(read_head(&mut answers).unwrap().0, "HTTP/1.1 100 Continue");

    let (mut container, _) = listener.accept().unwrap();
    let mut requests = BufReader::new(container.try_clone().unwrap());

    container
        .set_read_timeout(Some(Duration::from_secs(WAIT)))
        .unwrap();
    assert!(!read_head(&mut requests).unwrap().1.contains_key("expect"));

    for text in ["first", "later"] {
        write!(browser, "{text}").unwrap();
        requests.read_exact(&mut half).unwrap();
        assert_eq!(half, text.as_bytes());
    }

    reply(&mut container, "", "got it");
    assert_eq!(read_head(&mut answers).unwrap().0, "HTTP/1.1 200 OK");
}

#[test]
fn many_requests_at_once_are_all_answered() {
    let review = Published::new(Container::plain("x"));

    thread::scope(|scope| {
        let requests: Vec<_> = iter::repeat_n((), 16)
            .map(|()| scope.spawn(|| review.frame("GET", "/", &[]).status))
            .collect();

        for request in requests {
            assert_eq!(request.join().unwrap(), 200);
        }
    });

    assert!(
        review
            .container
            .seen()
            .iter()
            .all(|seen| seen.line.contains(LABEL))
    );
}
