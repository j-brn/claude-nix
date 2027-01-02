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

fn add_tasks(usage: &mut Usage, machine: &str, day: &str, rows: Vec<Row>) {
    let machine = Machine::new(machine).unwrap();

    usage.add_tasks(&machine, day.parse().unwrap(), &DayFile::new(rows).unwrap());
}

fn task_names(machine: &str, json: &str) -> BTreeMap<Machine, TaskNames> {
    BTreeMap::from([(
        Machine::new(machine).unwrap(),
        TaskNames::parse(json.as_bytes()).unwrap(),
    )])
}

fn text(usage: &Usage) -> String {
    text_with(usage, &BTreeMap::new())
}

fn text_with(usage: &Usage, task_names: &BTreeMap<Machine, TaskNames>) -> String {
    usage.text(&BTreeMap::new(), &BTreeMap::new(), task_names)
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
    let mut usage = usage(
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

    add_tasks(
        &mut usage,
        "one",
        "2027-01-30",
        vec![
            row("a (b)", "m", "task-1220-0815", 1, Some(1_234_567)),
            row("a (b)", "m", "task-1231-0900", 1, None),
        ],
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
    let names = task_names("one", r#"{"names":{"task-1220-0815":"away-days"}}"#);
    let text = usage.text(&limits, &last_push, &names);
    let today: Vec<&str> = text
        .lines()
        .filter(|line| !line.contains("window=\"7d\"") && !line.contains("window=\"30d\""))
        .filter(|line| !line.contains("week=") || line.contains("week=\"2027-01-25\""))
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

#[test]
fn the_directories_of_meta_sessions_are_one_project() {
    let named = |prefix: &str, input| -> Vec<Row> {
        (1..=20)
            .map(|i| row("a", "m", &format!("{prefix}{i:02}"), input, Some(1)))
            .collect()
    };
    let mut rows = named("-home-me--local-state-claude-task-task-1227-03", 100);

    rows.push(row("a", "m", "claude-task", 1, Some(1)));
    rows.extend(named("n", 1_000));

    let text = text(&usage(TODAY, &[("one", "2027-01-30", rows)]));
    let projects = values(
        &text,
        r#"claude_usage_project_tokens{window="today",project=""#,
        r#""} "#,
    );

    assert_eq!(projects.len(), 21);
    assert_eq!(projects[0], (OTHER, "1014"));
    assert_eq!(projects[1], ("claude-task", "2295"));
    assert!(text.contains(
        r#"claude_usage_project_cost_usd{window="today",project="claude-task"} 0.000021"#
    ));
}

#[test]
fn the_smallest_tasks_join_other_of_their_machine() {
    let tasks = |range: std::ops::RangeInclusive<u64>| -> Vec<Row> {
        range
            .map(|i| row("a", "m", &format!("t{i:02}"), i * 100, Some(1)))
            .collect()
    };
    let mut usage = Usage::new(TODAY);
    let mut two = vec![row("a", "m", OTHER, 1_000_000, Some(1))];

    two.extend(tasks(1..=15));
    add_tasks(&mut usage, "one", "2027-01-30", tasks(1..=17));
    add_tasks(&mut usage, "two", "2027-01-30", two);

    let text = text_with(
        &usage,
        &task_names("one", r#"{"names":{"t01":"small","t17":"large"}}"#),
    );
    let of = |machine| {
        values(
            &text,
            &format!(r#"claude_usage_task_tokens{{window="today",machine="{machine}",task=""#),
            r#""} "#,
        )
    };
    let (one, two) = (of("one"), of("two"));

    assert_eq!(one.len() + two.len(), 30 + 2);
    assert_eq!(one[0], (r#"(other)",name="(other)"#, "114"));
    assert_eq!(one[1], (r#"t02",name="t02"#, "214"));
    assert_eq!(one[16], (r#"t17",name="large"#, "1714"));
    assert_eq!(two[0], (r#"(other)",name="(other)"#, "1000128"));
    assert_eq!(two[1], (r#"t02",name="t02"#, "214"));
    assert!(text.contains(
        r#"claude_usage_task_cost_usd{window="today",machine="two",task="(other)",name="(other)"} 0.000002"#
    ));
}

#[test]
fn a_task_is_in_the_windows_of_its_days() {
    let mut usage = Usage::new(TODAY);

    for (day, input) in [
        ("2026-12-31", 1),
        ("2027-01-01", 10),
        ("2027-01-24", 100),
        ("2027-01-30", 1_000),
        ("2027-01-31", 10_000),
    ] {
        assert_eq!(
            usage.covers_tasks(day.parse().unwrap()),
            [10, 100, 1_000].contains(&input)
        );
        add_tasks(
            &mut usage,
            "one",
            day,
            vec![row("a", "m", "t", input, None)],
        );
    }

    assert_eq!(
        samples(&text(&usage), "claude_usage_task_tokens"),
        [
            r#"{window="today",machine="one",task="t",name="t"} 1014"#,
            r#"{window="7d",machine="one",task="t",name="t"} 1128"#,
            r#"{window="30d",machine="one",task="t",name="t"} 1152"#,
        ]
    );
}

#[test]
fn a_name_counts_for_its_machine_while_it_is_stored() {
    let mut usage = Usage::new(TODAY);

    for (machine, day) in [
        ("one", "2027-01-02"),
        ("one", "2027-01-30"),
        ("two", "2027-01-30"),
    ] {
        add_tasks(&mut usage, machine, day, vec![row("a", "m", "t", 1, None)]);
    }

    let names = |task_names: &BTreeMap<Machine, TaskNames>| -> Vec<String> {
        let text = text_with(&usage, task_names);

        ["one", "two"]
            .into_iter()
            .flat_map(|machine| {
                let labels = format!(
                    r#"claude_usage_task_tokens{{window="30d",machine="{machine}",task="t",name=""#
                );

                values(&text, &labels, r#""} "#)
            })
            .map(|(name, tokens)| format!("{name} {tokens}"))
            .collect()
    };

    assert_eq!(names(&BTreeMap::new()), ["t 30", "t 15"]);
    assert_eq!(
        names(&task_names("one", r#"{"names":{"t":"late"}}"#)),
        ["late 30", "t 15"]
    );
    assert_eq!(
        names(&task_names("one", r#"{"names":{}}"#)),
        ["t 30", "t 15"]
    );
}

#[test]
fn the_calendar_has_every_day_from_a_monday_until_today() {
    for (today, weekday, week, count) in [
        (date(2027, 1, 25), "Mon", "2027-01-25", 52 * 7 + 1),
        (date(2027, 1, 30), "Sat", "2027-01-25", 52 * 7 + 6),
        (date(2027, 1, 31), "Sun", "2027-01-25", 53 * 7),
        (date(2027, 2, 1), "Mon", "2027-02-01", 52 * 7 + 1),
    ] {
        let text = text(&Usage::new(today));
        let days = samples(&text, "claude_usage_calendar_tokens");
        let first = monday(today).checked_sub(364.days()).unwrap();

        assert_eq!(days.len(), count, "{today}");
        assert_eq!(
            days[0],
            format!(r#"{{day="{first}",week="{first}",weekday="Mon"}} 0"#)
        );
        assert_eq!(
            days[count - 1],
            format!(r#"{{day="{today}",week="{week}",weekday="{weekday}"}} 0"#)
        );
        assert!(days.is_sorted());
    }
}

#[test]
fn the_calendar_sums_the_machines_without_cache_reads() {
    let days = [
        ("one", "2026-12-06", vec![row("a", "m", "p", 1, None)]),
        ("one", "2027-01-29", vec![row("a", "m", "p", 10, None)]),
        (
            "two",
            "2027-01-29",
            vec![row("a", "m", "p", 100, None), row("b", "m", "p", 0, None)],
        ),
        ("one", "2027-01-31", vec![row("a", "m", "p", 1_000, None)]),
    ];
    let text = text(&usage(TODAY, &days));
    let used: Vec<&str> = samples(&text, "claude_usage_calendar_tokens")
        .into_iter()
        .filter(|sample| !sample.ends_with(" 0"))
        .collect();

    assert_eq!(
        used,
        [
            r#"{day="2026-12-06",week="2026-11-30",weekday="Sun"} 12"#,
            r#"{day="2027-01-29",week="2027-01-25",weekday="Fri"} 143"#,
        ]
    );
}

#[test]
fn a_day_before_the_history_is_only_in_the_calendar() {
    let recent = || ("one", "2027-01-30", vec![row("a", "m", "p", 1, Some(1))]);
    let old = ("old", "2026-12-31", vec![row("b", "n", "q", 1, None)]);
    let others = |days: &[(&str, &str, Vec<Row>)]| -> Vec<String> {
        text(&usage(TODAY, days))
            .lines()
            .filter(|line| !line.starts_with("claude_usage_calendar_tokens{"))
            .map(str::to_owned)
            .collect()
    };

    assert!(Usage::new(TODAY).covers(old.1.parse().unwrap()));
    assert_eq!(others(&[recent(), old]), others(&[recent()]));
}
