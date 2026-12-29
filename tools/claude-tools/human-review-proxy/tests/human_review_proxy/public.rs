use std::time::{Duration, Instant};

use crate::fixture::{DIFFIT, ID, Review, TOKEN};

const HOST: &str = "review.example";

fn start() -> Review {
    Review::start_with(DIFFIT, &[("REVIEW_PUBLIC_HOST", HOST)])
}

#[test]
fn difit_gets_the_path_without_the_prefix() {
    let review = start();
    let reply = review.get(&format!("/{ID}/echo?x=1"), &[("Host", HOST)]);

    assert_eq!(reply.status, 200);
    assert_eq!(reply.header("review-id"), Some(ID));
    assert_eq!(
        review.upstream.last("/echo?x=1").headers.get("cookie"),
        None
    );

    let index = review.get(&format!("/{ID}/"), &[("Host", HOST)]);

    assert_eq!(index.status, 200);
    assert!(index.body.contains(r#"<script src="__hr/bar.js" defer>"#));
}

#[test]
fn the_token_page_scopes_the_cookie_to_the_review() {
    let review = start();
    let reply = review.get(
        &format!("/{ID}/?t={TOKEN}"),
        &[("Host", HOST), ("Cookie", "")],
    );

    assert_eq!(reply.status, 200);
    assert_eq!(reply.header("review-id"), Some(ID));
    assert_eq!(
        reply.header("set-cookie"),
        Some(format!("hr={TOKEN}; HttpOnly; SameSite=Strict; Path=/{ID}/; Secure").as_str())
    );
}

#[test]
fn every_refusal_of_a_public_request_names_the_review() {
    let review = start();
    let echo = format!("/{ID}/echo");

    for (path, extra, status) in [
        ("/echo", &[] as &[(&str, &str)], 403),
        ("/", &[], 403),
        (&format!("/{ID}"), &[], 403),
        (&echo, &[("Cookie", "")], 403),
        (&echo, &[("Origin", "http://review.example")], 403),
        (&echo, &[("Sec-Fetch-Site", "same-site")], 403),
        (&format!("/{ID}/__hr/other"), &[], 404),
    ] {
        let headers = [&[("Host", HOST)], extra].concat();
        let reply = review.get(path, &headers);

        assert_eq!(reply.status, status, "{path} {extra:?}");
        assert_eq!(reply.header("review-id"), Some(ID), "{path} {extra:?}");
    }

    assert!(review.upstream.seen.lock().unwrap().is_empty());
    assert_eq!(
        review
            .get(
                &echo,
                &[("Host", HOST), ("Origin", "https://review.example")]
            )
            .status,
        200
    );
}

#[test]
fn local_and_foreign_hosts_get_no_review_id() {
    let review = start();

    for (path, headers, status) in [
        ("/echo", &[] as &[(&str, &str)], 200),
        ("/echo", &[("Cookie", "")], 403),
        ("/__hr/other", &[], 404),
        (&format!("/{ID}/echo"), &[("Host", "evil.example")], 403),
    ] {
        let reply = review.get(path, headers);

        assert_eq!(reply.status, status, "{path}");
        assert_eq!(reply.header("review-id"), None, "{path}");
    }
}

#[test]
fn without_a_public_host_the_public_form_is_refused() {
    let review = Review::start(DIFFIT);
    let reply = review.get(&format!("/{ID}/?t={TOKEN}"), &[("Host", HOST)]);

    assert_eq!(reply.status, 403);
    assert_eq!(reply.header("review-id"), None);
    assert_eq!(reply.header("set-cookie"), None);
}

#[test]
fn a_public_finish_waits_longer_for_the_last_comments() {
    let mut review = start();
    let start = Instant::now();
    let reply = review.request(
        "POST",
        &format!("/{ID}/__hr/finish"),
        &[("Host", HOST), ("Origin", "https://review.example")],
        "verdict=approve",
    );

    assert_eq!(reply.status, 200);
    assert_eq!(reply.header("review-id"), Some(ID));
    assert!(start.elapsed() >= Duration::from_secs(2));
    assert!(review.wait().0.success());
}
