use std::io::{BufReader, ErrorKind, Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use test_support::{Client, connect, read_head};

use crate::fixture::{Hub, day, day_with};

fn request_metrics(hub: &Hub) -> TcpStream {
    let client = Client {
        port: hub.metrics_port,
        ..hub.client("one")
    };
    let mut conn = connect(client.port);

    conn.write_all(client.raw_request("GET", "/metrics", &[], "").as_bytes())
        .unwrap();

    conn
}

#[test]
fn the_metrics_have_a_listener_of_their_own() {
    let hub = Hub::start(&["one", "two"]);

    hub.put("one", &format!("days/{}", day(0)), &day_with(5));
    hub.put("two", &format!("days/{}", day(0)), &day_with(6));

    let reply = hub.metrics();

    assert_eq!(reply.status, 200);
    assert_eq!(
        reply.header("content-type"),
        Some("text/plain; version=0.0.4; charset=utf-8")
    );

    for (machine, input) in [("one", 5), ("two", 6)] {
        let sample = format!(
            r#"claude_usage_tokens{{window="7d",machine="{machine}",account="a",model="m",kind="input"}} {input}"#
        );

        assert!(reply.body.contains(&sample), "{}", reply.body);
    }

    assert_eq!(
        hub.client("one").request("GET", "/metrics", &[], "").status,
        404
    );

    let usage_on_metrics = Client {
        port: hub.metrics_port,
        ..hub.client("one")
    };

    assert_eq!(
        usage_on_metrics
            .request("GET", "/v1/usage/index", &[], "")
            .status,
        404
    );
}

#[test]
fn the_metrics_are_computed_once_a_minute() {
    let hub = Hub::start(&["one"]);
    let before = hub.metrics().body;

    hub.put("one", &format!("days/{}", day(0)), &day_with(5));

    assert_eq!(hub.metrics().body, before);
}

#[test]
fn a_client_that_never_reads_does_not_stop_others() {
    let hub = Hub::start(&["one"]);
    let _silent: Vec<_> = (0..8).map(|_| request_metrics(&hub)).collect();

    assert_eq!(hub.metrics().status, 200);
}

#[test]
fn a_connection_beyond_the_most_waits_for_a_free_one() {
    let hub = Hub::start(&["one"]);
    let mut idle: Vec<_> = (0..32).map(|_| connect(hub.metrics_port)).collect();
    let mut waiting = request_metrics(&hub);

    waiting
        .set_read_timeout(Some(Duration::from_millis(500)))
        .unwrap();
    assert_eq!(
        waiting.read(&mut [0]).unwrap_err().kind(),
        ErrorKind::WouldBlock
    );
    waiting
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    idle.pop();

    let (status, _) = read_head(&mut BufReader::new(waiting)).unwrap();

    assert_eq!(status, "HTTP/1.1 200 OK");
}
