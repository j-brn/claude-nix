use std::fs;

use crate::fixture::{DIFFIT, Review, TOKEN};

const MOVED: &str =
    r#"printf '\n difit server started on http://127.0.0.1:%s\n' "$(($4 + 1))"; exec sleep 1000"#;

const DIES: &str =
    r#"printf '\n difit server started on http://127.0.0.1:%s\n' "$4"; sleep 0.5; exit 3"#;

#[test]
fn difit_on_another_port_exits_non_zero() {
    let mut review = Review::start(MOVED);
    let (status, stdout) = review.wait();

    assert!(!status.success());
    assert_eq!(review.port, 0);
    assert_eq!(stdout, "");
    assert!(
        review.stderr().contains(&format!(
            "difit came up on port {} instead of {}",
            review.upstream.port + 1,
            review.upstream.port
        )),
        "{}",
        review.stderr()
    );
}

#[test]
fn difit_exiting_ends_the_proxy() {
    let mut review = Review::start(DIES);

    assert_ne!(review.port, 0);

    let (status, stdout) = review.wait();

    assert!(!status.success());
    assert_eq!(stdout, "");
    assert!(
        review.stderr().contains("difit exited (exit status: 3)"),
        "{}",
        review.stderr()
    );
}

#[test]
fn difit_does_not_get_the_token() {
    let review = Review::start(&format!(
        "declare -x > \"${{index%/*}}/environment\"; {DIFFIT}"
    ));
    let environment = fs::read_to_string(review.dir.join("environment")).unwrap();

    assert!(environment.contains("HR_ID="), "{environment}");
    assert!(!environment.contains("HR_TOKEN"));
    assert!(!environment.contains(TOKEN));
}

#[test]
fn malformed_settings_exit_non_zero() {
    let cases = [
        ("HR_TOKEN", TOKEN[1..].to_string()),
        ("HR_TOKEN", format!("{TOKEN}a")),
        ("HR_TOKEN", format!("+{}", &TOKEN[1..])),
        ("HR_TOKEN", String::new()),
        ("HR_ID", "0123456789abcdeg".to_string()),
        ("HR_ID", String::new()),
        ("REVIEW_PUBLIC_HOST", "review.example:443".to_string()),
        (
            "REVIEW_PUBLIC_HOST",
            "review.example; script-src *".to_string(),
        ),
    ];

    for (name, value) in &cases {
        let mut review = Review::start_with(DIFFIT, &[(name, value)]);
        let (status, stdout) = review.wait();

        assert!(!status.success(), "{name}={value}");
        assert_eq!(stdout, "");
        assert!(
            review.stderr().contains(&format!("{name} must be")),
            "{}",
            review.stderr()
        );
        assert!(
            !review.dir.join("stdin").exists(),
            "difit started with {name}={value}"
        );
    }
}
