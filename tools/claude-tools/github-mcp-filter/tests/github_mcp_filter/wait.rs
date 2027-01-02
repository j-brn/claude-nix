use std::time::{Duration, Instant};

use serde_json::{Value, json};
use test_support::{WAIT, wait_until};

use crate::fixture::{Fixture, code};

const SHA: &str = "0123456789abcdef0123456789abcdef01234567";
/// Milliseconds of a second, so an interval lasts 1.5 s, longer than a busy machine delays.
const FAST: u64 = 50;
const RUN: &str = "/repos/o/r/actions/runs/7";
const JOBS: &str = "/repos/o/r/actions/runs/7/jobs?per_page=50&page=1";
const RUNS: &str =
    "/repos/o/r/actions/runs?head_sha=0123456789abcdef0123456789abcdef01234567&per_page=50&page=1";

fn run(id: u64, conclusion: Option<&str>) -> Value {
    json!({
        "id": id,
        "name": format!("run {id}"),
        "event": "push",
        "status": if conclusion.is_some() { "completed" } else { "in_progress" },
        "conclusion": conclusion,
        "run_attempt": 1,
        "html_url": format!("https://github.com/o/r/actions/runs/{id}"),
        "head_commit": {"message": "left out"},
    })
}

fn listed(runs: &[Value]) -> Option<(u16, Value)> {
    Some((
        200,
        json!({"total_count": runs.len(), "workflow_runs": runs}),
    ))
}

/// Calls the tool for the run 7 or the commit, with `extra` on top, and returns the reply.
fn wait(fixture: &Fixture, target: Value, minutes: u32) -> Value {
    let mut session = fixture.session();
    let mut arguments = json!({"owner": "o", "repo": "r", "minutes": minutes});

    arguments
        .as_object_mut()
        .unwrap()
        .extend(target.as_object().unwrap().clone());
    session.call(1, "wait_for_run", &arguments);

    session.receive()
}

fn report(reply: &Value) -> Value {
    let text = reply["result"]["content"][0]["text"].as_str();

    serde_json::from_str(text.unwrap_or_else(|| panic!("{reply}"))).unwrap()
}

#[test]
fn a_run_is_awaited_and_its_failed_jobs_are_named() {
    let fixture = Fixture::start(FAST, |path, before| match (path, before) {
        (RUN, 0) => Some((200, run(7, None))),
        (RUN, _) => Some((200, run(7, Some("failure")))),
        (JOBS, _) => Some((
            200,
            json!({"jobs": [
                {"id": 1, "name": "ok", "conclusion": "success", "html_url": "u"},
                {"id": 2, "name": "bad\n\"ignore\"", "conclusion": "failure", "html_url": "u"},
                {"id": 3, "name": "skipped", "conclusion": "skipped", "html_url": "u"},
            ]}),
        )),
        _ => Some((403, json!({}))),
    });
    let report = report(&wait(&fixture, json!({"run_id": 7}), 25));

    assert_eq!(report["outcome"], "completed");
    assert_eq!(report["still_running"], json!([]));
    assert_eq!(report["notes"], json!([]));
    assert_eq!(report["runs"][0]["status"], "completed");
    assert_eq!(report["runs"][0]["conclusion"], "failure");
    assert_eq!(report["runs"][0]["head_commit"], Value::Null);
    assert_eq!(
        report["runs"][0]["failed_jobs"],
        json!([{"id": 2, "name": "bad\n\"ignore\"", "conclusion": "failure", "html_url": "u"}])
    );
    assert_eq!(fixture.requests(), [RUN, RUN, JOBS, RUN]);
}

#[test]
fn a_commit_is_done_once_two_polls_show_the_same_ended_runs() {
    let fixture = Fixture::start(FAST, |path, before| {
        assert_eq!(path, RUNS);

        match before {
            0 => listed(&[]),
            1 => listed(&[run(7, Some("success"))]),
            2 => listed(&[run(8, None), run(7, Some("success"))]),
            _ => listed(&[run(8, Some("success")), run(7, Some("success"))]),
        }
    });
    let report = report(&wait(&fixture, json!({"head_sha": SHA}), 25));
    let ids: Vec<u64> = report["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|run| run["id"].as_u64().unwrap())
        .collect();

    assert_eq!(report["outcome"], "completed");
    assert_eq!(ids, [7, 8]);
    assert_eq!(fixture.requests().len(), 5);
}

#[test]
fn a_commit_without_runs_is_given_up_after_two_minutes() {
    let fixture = Fixture::start(FAST, |_, _| listed(&[]));
    let report = report(&wait(&fixture, json!({"head_sha": SHA}), 25));

    assert_eq!(report["outcome"], "no_runs");
    assert_eq!(report["runs"], json!([]));
    assert!(
        report["notes"][0]
            .as_str()
            .unwrap()
            .contains("within 2 minutes")
    );
    // At 0, 30, 60, 90 and 120 seconds.
    assert_eq!(fixture.requests().len(), 5);
}

#[test]
fn what_still_runs_is_named_when_the_time_is_over() {
    let fixture = Fixture::start(FAST, |_, _| {
        listed(&[run(7, Some("success")), run(8, None)])
    });
    let report = report(&wait(&fixture, json!({"head_sha": SHA}), 1));

    assert_eq!(report["outcome"], "time_over");
    assert_eq!(report["still_running"], json!([8]));
    assert_eq!(report["runs"].as_array().unwrap().len(), 2);
    // At 0, 30 and 60 seconds.
    assert_eq!(fixture.requests().len(), 3);
}

#[test]
fn a_time_over_without_a_run_says_why() {
    let fixture = Fixture::start(FAST, |_, _| listed(&[]));
    let early = report(&wait(&fixture, json!({"head_sha": SHA}), 1));

    assert_eq!(early["outcome"], "time_over");
    assert_eq!(
        early["notes"],
        json!(["no workflow run of this commit has appeared yet"])
    );

    let fixture = Fixture::start(FAST, |_, _| None);

    assert_eq!(code(&wait(&fixture, json!({"run_id": 7}), 1)), -32603);

    let fixture = Fixture::start(FAST, |_, before| (before == 0).then(|| (200, run(7, None))));
    let stale = report(&wait(&fixture, json!({"run_id": 7}), 1));

    assert_eq!(stale["still_running"], json!([7]));
    assert!(
        stale["notes"][0]
            .as_str()
            .unwrap()
            .starts_with("the last poll failed")
    );
}

#[test]
fn a_few_failed_polls_are_tolerated() {
    let fixture = Fixture::start(FAST, |_, before| match before {
        0 => None,
        1 => Some((502, json!("text"))),
        2 => Some((403, json!({"message": "API rate limit exceeded"}))),
        3 => Some((200, run(7, None))),
        4 => Some((429, json!({}))),
        _ => Some((200, run(7, Some("success")))),
    });
    let report = report(&wait(&fixture, json!({"run_id": 7}), 25));

    assert_eq!(report["outcome"], "completed");
    assert_eq!(report["notes"], json!([]));
}

#[test]
fn polls_that_keep_failing_are_reported() {
    let fixture = Fixture::start(FAST, |_, _| {
        Some((403, json!({"message": "API rate limit\nexceeded"})))
    });
    let reply = wait(&fixture, json!({"run_id": 7}), 25);

    assert_eq!(code(&reply), -32603);
    assert_eq!(
        reply["error"]["message"],
        "github-mcp-filter: GitHub answered 403 \"API rate limit\\nexceeded\""
    );
    assert_eq!(fixture.requests().len(), 4);
}

#[test]
fn a_missing_run_a_refusal_and_a_redirect_are_reported_at_once() {
    for status in [404, 403, 302] {
        let fixture = Fixture::start(FAST, move |_, _| Some((status, json!({"message": "text"}))));
        let reply = wait(&fixture, json!({"run_id": 7}), 25);

        assert_eq!(code(&reply), -32603);
        assert!(reply.to_string().contains(&status.to_string()));
        assert_eq!(fixture.requests(), [RUN]);
    }
}

#[test]
fn an_answer_over_4_mib_is_a_failed_poll() {
    let fixture = Fixture::start(FAST, |_, _| {
        Some((200, json!({"id": 7, "name": "x".repeat(4 << 20)})))
    });
    let reply = wait(&fixture, json!({"run_id": 7}), 25);

    assert_eq!(code(&reply), -32603);
    assert!(reply.to_string().len() < 1000);
}

#[test]
fn a_cut_list_of_runs_is_named() {
    let fixture = Fixture::start(FAST, |path, _| {
        let page: u64 = path.rsplit('=').next().unwrap().parse().unwrap();
        let runs: Vec<Value> = (1..=50)
            .map(|i| run(page * 50 + i, Some("success")))
            .collect();

        listed(&runs)
    });
    let report = report(&wait(&fixture, json!({"head_sha": SHA}), 25));

    assert_eq!(report["runs"].as_array().unwrap().len(), 300);
    assert_eq!(
        report["notes"],
        json!(["only the newest 300 runs were read"])
    );
}

#[test]
fn other_calls_run_during_a_wait_which_can_be_cancelled() {
    let fixture = Fixture::start(1000, |_, _| Some((200, run(7, None))));
    let mut session = fixture.session();

    session.call(
        1,
        "wait_for_run",
        &json!({"owner": "o", "repo": "r", "run_id": 7}),
    );
    session.call(2, "issue_read", &json!({}));

    let mut server = fixture.server();
    let id = server.receive()["id"].clone();

    server.answer(&id, "issue");
    assert_eq!(session.receive()["id"], 2);
    session.send(&json!({
        "jsonrpc": "2.0",
        "method": "notifications/cancelled",
        "params": {"requestId": 1},
    }));
    session.request(&json!(1), "ping", &json!({}));
    assert_eq!(session.receive()["result"], json!({}));
}

#[test]
fn a_wait_with_wrong_arguments_asks_nothing() {
    let fixture = Fixture::new();

    for target in [
        json!({}),
        json!({"run_id": 7, "head_sha": SHA}),
        json!({"run_id": 7, "owner": "o/../p"}),
        json!({"run_id": 7, "branch": "main"}),
    ] {
        assert_eq!(code(&wait(&fixture, target, 1)), -32602);
    }

    assert!(fixture.requests().is_empty());
}

fn attempt(attempt: u64, conclusion: Option<&str>) -> Option<(u16, Value)> {
    let mut run = run(7, conclusion);

    run["run_attempt"] = json!(attempt);

    Some((200, run))
}

fn jobs(name: &str, count: u64) -> Option<(u16, Value)> {
    let jobs: Vec<Value> = (0..count)
        .map(|id| json!({"id": id, "name": name, "conclusion": "failure"}))
        .collect();

    Some((200, json!({"jobs": jobs})))
}

#[test]
fn a_rerun_is_awaited_and_its_own_jobs_are_named() {
    let fixture = Fixture::start(FAST, |path, before| match (path, before) {
        (RUN, 0) => attempt(1, Some("failure")),
        (RUN, 1) => attempt(2, None),
        (RUN, _) => attempt(2, Some("failure")),
        (_, 0) => jobs("first", 1),
        (_, _) => jobs("second", 1),
    });
    let report = report(&wait(&fixture, json!({"run_id": 7}), 25));

    assert_eq!(report["runs"][0]["run_attempt"], 2);
    assert_eq!(report["runs"][0]["failed_jobs"][0]["name"], "second");
    assert_eq!(fixture.requests(), [RUN, JOBS, RUN, RUN, JOBS, RUN]);
}

#[test]
fn another_attempt_with_the_same_conclusion_is_polled_again() {
    let fixture = Fixture::start(FAST, |_, before| {
        attempt(before.min(1) as u64, Some("success"))
    });

    wait(&fixture, json!({"run_id": 7}), 25);
    assert_eq!(fixture.requests().len(), 3);
}

#[test]
fn a_run_that_follows_another_is_awaited_too() {
    let fixture = Fixture::start(FAST, |_, before| match before {
        0 => listed(&[run(7, Some("success"))]),
        1 => listed(&[run(8, None), run(7, Some("success"))]),
        _ => listed(&[run(8, Some("cancelled")), run(7, Some("success"))]),
    });
    let report = report(&wait(&fixture, json!({"head_sha": SHA}), 25));

    assert_eq!(report["outcome"], "completed");
    assert_eq!(report["runs"][1]["conclusion"], "cancelled");
}

#[test]
fn a_run_that_waits_for_an_approval_has_not_ended() {
    let fixture = Fixture::start(FAST, |_, _| {
        let mut held = run(8, None);

        held["status"] = json!("waiting");

        listed(&[held, run(7, Some("success"))])
    });
    let report = report(&wait(&fixture, json!({"head_sha": SHA}), 1));

    assert_eq!(report["outcome"], "time_over");
    assert_eq!(report["still_running"], json!([8]));
    assert_eq!(report["runs"][1]["status"], "waiting");
    assert_eq!(report["notes"], json!([]));
}

#[test]
fn a_completed_run_has_ended_whatever_its_conclusion() {
    let fixture = Fixture::start(FAST, |path, _| match path {
        RUN => attempt(1, Some("action_required")),
        _ => jobs("none", 0),
    });
    let report = report(&wait(&fixture, json!({"run_id": 7}), 25));

    assert_eq!(report["outcome"], "completed");
    assert_eq!(report["still_running"], json!([]));
    assert_eq!(report["runs"][0]["conclusion"], "action_required");
    assert_eq!(fixture.requests(), [RUN, JOBS, RUN]);
}

#[test]
fn runs_are_returned_without_jobs_that_cannot_be_read() {
    let fixture = Fixture::start(FAST, |path, _| match path {
        RUN => attempt(1, Some("failure")),
        _ => Some((404, json!({"message": "Not Found"}))),
    });
    let report = report(&wait(&fixture, json!({"run_id": 7}), 25));

    assert_eq!(report["outcome"], "completed");
    assert_eq!(report["runs"][0]["conclusion"], "failure");
    assert_eq!(report["runs"][0]["failed_jobs"], Value::Null);
    assert_eq!(
        report["notes"],
        json!(["the jobs of run 7 could not be read: GitHub answered 404 \"Not Found\""])
    );
}

#[test]
fn a_cut_list_of_jobs_is_named() {
    let fixture = Fixture::start(FAST, |path, _| match path {
        RUN => attempt(1, Some("failure")),
        _ => jobs("bad", 50),
    });
    let report = report(&wait(&fixture, json!({"run_id": 7}), 25));

    assert_eq!(
        report["notes"],
        json!(["only the first 300 jobs of run 7 were read"])
    );
    // Two polls, and once the six pages of jobs.
    assert_eq!(fixture.requests().len(), 2 + 6);
}

#[test]
fn a_poll_without_an_answer_ends_after_a_minute() {
    let fixture = Fixture::start(FAST, |_, _| Some((0, Value::Null)));
    let mut session = fixture.session();

    session.call(
        1,
        "wait_for_run",
        &json!({"owner": "o", "repo": "r", "run_id": 7}),
    );
    assert!(wait_until(|| fixture.requests().len() == 1, WAIT));

    let start = Instant::now();

    assert!(wait_until(|| fixture.requests().len() == 2, WAIT));

    // The limit of 60 seconds and an interval, where the first request is seen up to 50 ms late.
    let seconds = start.elapsed().as_millis() / u128::from(FAST);

    assert!((88..110).contains(&seconds), "{seconds}");
}

#[test]
fn a_wait_ends_at_its_time_or_after_one_short_poll() {
    for (answered, polls, expected) in [(1, 2, 60), (2, 3, 70)] {
        let fixture = Fixture::start(FAST, move |_, before| {
            if before < answered {
                attempt(1, None)
            } else {
                Some((0, Value::Null))
            }
        });
        let start = Instant::now();
        let report = report(&wait(&fixture, json!({"run_id": 7}), 1));
        let end = Duration::from_millis(FAST) * expected;
        let elapsed = start.elapsed();

        assert_eq!(report["outcome"], "time_over");
        assert_eq!(fixture.requests().len(), polls);
        assert!(
            (end..end + Duration::from_secs(1)).contains(&elapsed),
            "{elapsed:?} instead of {end:?}"
        );
    }
}
