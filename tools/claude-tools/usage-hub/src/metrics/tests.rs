use jiff::civil::date;

use super::*;

const TODAY: Date = date(2027, 1, 30);

fn row(account: &str, model: &str, project: &str, input: u64, usd_micro: Option<u64>) -> Row {
    let count = |n| Int53::try_from(n).unwrap();

    Row {
        account: Account::new(account).unwrap(),
        model: Model::new(model).unwrap(),
        project: Project::new(project).unwrap(),
        input: count(input),
        output: count(2),
        cache_read: count(3),
        cache_write: count(4),
        unclassified: count(5),
        calls: count(1),
        usd_micro: usd_micro.map(count),
    }
}

fn usage(today: Date, days: &[(&str, &str, Vec<Row>)]) -> Usage {
    let mut usage = Usage::new(today);

    for (machine, day, rows) in days {
        let day = day.parse().unwrap();

        if usage.covers(day) {
            let machine = Machine::new(*machine).unwrap();

            usage.add(&machine, day, &DayFile::new(rows.clone()).unwrap());
        }
    }

    usage
}

fn text(usage: &Usage) -> String {
    usage.text(&BTreeMap::new(), &BTreeMap::new())
}

fn samples<'a>(text: &'a str, name: &str) -> Vec<&'a str> {
    text.lines()
        .filter_map(|line| line.strip_prefix(name))
        .filter(|rest| rest.starts_with('{'))
        .collect()
}

fn values<'a>(text: &'a str, before: &str, between: &str) -> Vec<(&'a str, &'a str)> {
    text.lines()
        .filter_map(|line| line.strip_prefix(before)?.split_once(between))
        .collect()
}

#[test]
fn the_text_of_every_metric() {
    let usage = usage(
        TODAY,
        &[(
            "one",
            "2027-01-30",
            vec![
                row("a (b)", "m", "p", 1, Some(1_234_567)),
                row("a (b)", "m", "q", 1, None),
            ],
        )],
    );
    let limit = |name, percent, resets_at: Option<u64>| Limit {
        name: usage_format::LimitName::new(name).unwrap(),
        percent: usage_format::Percent::try_from(percent).unwrap(),
        resets_at: resets_at.map(|n| Int53::try_from(n).unwrap()),
    };
    let limits = BTreeMap::from([(
        Account::new("a (b)").unwrap(),
        vec![
            limit("5-hour", 90, Some(1_800_000_000)),
            limit("week", 7, None),
        ],
    )]);
    let last_push = BTreeMap::from([(
        Machine::new("one").unwrap(),
        Int53::try_from(1_799_999_999).unwrap(),
    )]);
    let text = usage.text(&limits, &last_push);
    let today: Vec<&str> = text
        .lines()
        .filter(|line| !line.contains("window=\"7d\"") && !line.contains("window=\"30d\""))
        .collect();

    assert_eq!(today.join("\n") + "\n", include_str!("expected.txt"));
}

#[test]
fn a_window_moves_at_the_day_change() {
    let days = [
        ("one", "2026-12-31", vec![row("a", "m", "p", 1, None)]),
        ("one", "2027-01-01", vec![row("a", "m", "p", 10, None)]),
        ("one", "2027-01-23", vec![row("a", "m", "p", 100, None)]),
        ("one", "2027-01-24", vec![row("a", "m", "p", 1_000, None)]),
        ("one", "2027-01-29", vec![row("a", "m", "p", 10_000, None)]),
        ("one", "2027-01-30", vec![row("a", "m", "p", 100_000, None)]),
        (
            "one",
            "2027-01-31",
            vec![row("a", "m", "p", 1_000_000, None)],
        ),
    ];
    let inputs = |today| {
        let text = text(&usage(today, &days));

        WINDOWS.map(|(window, _)| {
            let labels = format!(
                r#"{{window="{window}",machine="one",account="a",model="m",kind="input"}} "#
            );

            samples(&text, "claude_usage_tokens")
                .into_iter()
                .find_map(|sample| sample.strip_prefix(&labels))
                .unwrap()
                .to_owned()
        })
    };

    assert_eq!(inputs(TODAY), ["100000", "111000", "111110"]);
    assert_eq!(inputs(date(2027, 1, 31)), ["1000000", "1110000", "1111100"]);
}

#[test]
fn the_history_has_the_last_thirty_days() {
    let days = ["2026-12-31", "2027-01-01", "2027-01-30", "2027-01-31"]
        .map(|day| ("one", day, vec![row("a", "m", "p", 1, None)]));
    let text = text(&usage(TODAY, &days));
    let inputs: Vec<&str> = samples(&text, "claude_usage_day_tokens")
        .into_iter()
        .filter(|sample| sample.contains("input"))
        .collect();

    assert_eq!(
        inputs,
        [
            r#"{day="2027-01-01",machine="one",kind="input"} 1"#,
            r#"{day="2027-01-30",machine="one",kind="input"} 1"#,
        ]
    );
}

#[test]
fn the_smallest_models_and_projects_join_other() {
    let mut rows = vec![row("a", OTHER, OTHER, 1_000_000, Some(1))];

    for i in 1..=21 {
        let name = format!("n{i:02}");

        rows.push(row("a", &name, &name, i * 100, Some(1)));
    }

    let text = text(&usage(TODAY, &[("one", "2027-01-30", rows)]));
    let models = values(
        &text,
        r#"claude_usage_tokens{window="today",machine="one",account="a",model=""#,
        r#"",kind="input"} "#,
    );
    let projects = values(
        &text,
        r#"claude_usage_project_tokens{window="today",project=""#,
        r#""} "#,
    );

    assert_eq!(models.len(), 16);
    assert_eq!(models[0], (OTHER, "1002100"));
    assert_eq!(models[1], ("n07", "700"));
    assert_eq!(projects.len(), 21);
    assert_eq!(projects[0], (OTHER, "1000128"));
    assert_eq!(projects[1], ("n02", "214"));
}

#[test]
fn a_model_is_ranked_by_its_sum_over_machines_and_accounts() {
    let named = |account: &'static str, range: std::ops::Range<u64>| {
        range.map(move |i| row(account, &format!("m{i:02}"), "p", 1000, None))
    };
    let mut one: Vec<Row> = named("a", 0..15).collect();
    let two = vec![row("a", "split", "p", 600, None)];

    one.push(row("a", "split", "p", 600, None));

    let text = text(&usage(
        TODAY,
        &[("one", "2027-01-30", one), ("two", "2027-01-30", two)],
    ));

    assert!(text.contains(r#"machine="two",account="a",model="split",kind="input"} 600"#));
    assert!(text.contains(r#"machine="one",account="a",model="(other)",kind="input"} 1000"#));
}

#[test]
fn the_largest_counts_do_not_overflow() {
    let max = u64::from(Int53::MAX);
    let days: Vec<_> = ["2027-01-29", "2027-01-30"]
        .into_iter()
        .map(|day| {
            let rows = (0..2000)
                .map(|i| {
                    let project = format!("p{:03}", i % 200);

                    row("a", &format!("m{:02}", i / 200), &project, max, Some(max))
                })
                .collect();

            ("one", day, rows)
        })
        .collect();
    let text = text(&usage(TODAY, &days));
    let sum = u128::from(max) * 4000;
    let other = u128::from(max) * 180 * 20;

    assert!(sum > u128::from(u64::MAX));
    assert!(text.contains(&format!(
        r#"claude_usage_project_cost_usd{{window="7d",project="(other)"}} {}.{:06}"#,
        other / 1_000_000,
        other % 1_000_000
    )));
}

#[test]
fn the_smallest_accounts_of_a_machine_join_other() {
    let accounts = |count: u64| -> Vec<Row> {
        (1..=count)
            .map(|i| row(&format!("n{i:02}"), "m", "p", i * 100, None))
            .collect()
    };
    let inputs = |days: &[(&str, &str, Vec<Row>)], machine: &str| -> Vec<(String, String)> {
        let text = text(&usage(TODAY, days));

        values(
            &text,
            &format!(r#"claude_usage_tokens{{window="30d",machine="{machine}",account=""#),
            r#"",model="m",kind="input"} "#,
        )
        .into_iter()
        .map(|(account, input)| (account.to_owned(), input.to_owned()))
        .collect()
    };
    let pair = |account: &str, input: &str| (account.to_owned(), input.to_owned());
    let at_bound = inputs(&[("one", "2027-01-30", accounts(20))], "one");

    assert_eq!(at_bound.len(), 20);
    assert_eq!(at_bound[0], pair("n01", "100"));

    let days = [
        ("one", "2027-01-29", accounts(20)),
        (
            "one",
            "2027-01-30",
            vec![
                row(OTHER, "m", "p", 1_000_000, None),
                row("n21", "m", "p", 2_100, None),
            ],
        ),
        ("two", "2027-01-30", vec![row("n01", "m", "p", 7, None)]),
    ];
    let one = inputs(&days, "one");

    assert_eq!(one.len(), 21);
    assert_eq!(one[0], pair(OTHER, "1000100"));
    assert_eq!(one[1], pair("n02", "200"));
    assert_eq!(inputs(&days, "two"), [pair("n01", "7")]);
}
