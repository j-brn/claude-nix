use std::io::{BufReader, ErrorKind, Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use test_support::{Client, WAIT, connect, read_head, wait_until};

use crate::fixture::{EMPTY_DAY, Hub, day, day_with};

// The service asks for the body only once the upload has its turn.
fn start_upload(client: &Client, path: &str) -> TcpStream {
    let length = EMPTY_DAY.len().to_string();
    let head = client.raw_request(
        "PUT",
        &format!("/v1/usage/{path}"),
        &[("Content-Length", &length), ("Expect", "100-continue")],
        "",
    );
    let mut conn = connect(client.port);

    conn.write_all(head.as_bytes()).unwrap();

    conn
}

fn status(conn: &TcpStream) -> String {
    read_head(&mut BufReader::new(conn)).unwrap().0
}

#[test]
fn at_most_two_uploads_of_a_machine_run_at_once() {
    let hub = Hub::start(&["one", "two"]);
    let client = hub.client("one");
    let today = format!("days/{}", day(0));
    let mut stalled: Vec<TcpStream> = ["tasks/2026-12-01", "task-names"]
        .into_iter()
        .map(|path| {
            let conn = start_upload(&client, path);

            assert_eq!(status(&conn), "HTTP/1.1 100 Continue");
            conn
        })
        .collect();
    let mut third = start_upload(&client, &today);

    third
        .set_read_timeout(Some(Duration::from_millis(500)))
        .unwrap();
    assert_eq!(
        third.read(&mut [0]).unwrap_err().kind(),
        ErrorKind::WouldBlock
    );
    third
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();

    assert!(hub.index("one").machines.is_empty());
    assert_eq!(hub.put("two", &today, EMPTY_DAY).status, 204);

    stalled.pop();
    assert_eq!(status(&third), "HTTP/1.1 100 Continue");
    third.write_all(EMPTY_DAY.as_bytes()).unwrap();
    assert_eq!(status(&third), "HTTP/1.1 204 No Content");
}

#[test]
fn a_failed_write_is_logged_with_its_day_and_machine() {
    let hub = Hub::start(&["one"]);
    let today = day(0);

    std::fs::remove_dir_all(hub.state.join("one")).unwrap();

    let reply = hub.put("one", &format!("days/{today}"), &day_with(1));
    let line = format!("claude-usage-hub: storing {today} of one: writing the file: ");

    assert_eq!(reply.status, 500);
    assert_eq!(reply.body, "internal error");
    assert!(
        wait_until(|| hub.stderr.text().contains(&line), WAIT),
        "{}",
        hub.stderr.text()
    );
}
