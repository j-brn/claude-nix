use crate::fixture::{FRAME, Server, TOKEN};

#[test]
fn malformed_settings_exit_non_zero() {
    let cases = [
        ("DR_TOKEN", TOKEN[1..].to_string()),
        ("DR_TOKEN", format!("{TOKEN}a")),
        ("DR_TOKEN", format!("+{}", &TOKEN[1..])),
        ("DR_TOKEN", String::new()),
        ("DR_ID", "0123456789abcdeg".to_string()),
        ("DR_ID", String::new()),
        ("DR_FRAME", FRAME[1..].to_string()),
        ("DR_FRAME", String::new()),
        ("DR_TASK", "a b".to_string()),
        ("DR_TASK", "a/b".to_string()),
        ("DR_TASK", "x".repeat(129)),
        ("DR_PORT", "port".to_string()),
        ("REVIEW_PUBLIC_HOST", "review.example:443".to_string()),
        ("REVIEW_PUBLIC_FRAME_HOST", "Frame.example".to_string()),
        ("REVIEW_PUBLIC_FRAME_HOST", "frame.example".to_string()),
    ];

    for (name, value) in &cases {
        let mut server = Server::start_with(&[(name, value)]);

        assert!(!server.wait().success(), "{name}={value}");
        assert!(
            server
                .stderr()
                .contains(&format!("design-review-server: {name} ")),
            "{}",
            server.stderr()
        );
    }

    let server = Server::start_with(&[("DR_TASK", &"x".repeat(128))]);

    assert_ne!(server.port, 0);
    drop(server);

    let server = Server::start_with(&[("DR_TASK", "")]);

    assert_eq!(server.state()["task"], "");
}
