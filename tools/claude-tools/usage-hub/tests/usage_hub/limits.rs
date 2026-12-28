use std::time::SystemTime;

use usage_format::Int53;

use crate::fixture::Hub;

fn report(fetched_at: u64, percent: u16) -> String {
    format!(
        r#"{{"fetched_at":{fetched_at},"accounts":[{{"account":"a","limits":[{{"name":"week","percent":{percent},"resets_at":null}}]}}]}}"#
    )
}

#[test]
fn the_newest_report_reaches_the_metrics() {
    let hub = Hub::start(&["one", "two", "three"]);
    let now = u64::from(Int53::from(SystemTime::now()));

    assert_eq!(hub.put("one", "limits", &report(now - 5, 11)).status, 204);
    assert_eq!(hub.put("two", "limits", &report(now - 60, 22)).status, 204);
    assert_eq!(hub.put("three", "limits", &report(now, 1001)).status, 422);

    let metrics = hub.metrics().body;
    let percents: Vec<&str> = metrics
        .lines()
        .filter(|line| line.starts_with("claude_limit_percent{"))
        .collect();
    let index = hub.index("one");
    let machines: Vec<&str> = index.machines.keys().map(|m| m.as_str()).collect();

    assert_eq!(
        percents,
        [r#"claude_limit_percent{account="a",limit="week"} 11"#]
    );
    assert_eq!(machines, ["one", "two"]);
    assert_eq!(hub.files("limits"), ["one.json", "two.json"]);
}
