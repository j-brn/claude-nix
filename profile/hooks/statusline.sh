# Claude Code status line: model, effort, context usage and any 5h / 7d / spend windows.

jq -r '
  def short: if . >= 1000000 then "\(. / 100000 | round / 10)M" else "\(. / 1000 | round)k" end;
  def bar: (. / 10 | floor) as $n | ("▓" * $n) + ("░" * (10 - $n));
  ($ENV.STATUSLINE_NOW | tonumber? // now) as $now
  | def window($label):
      select(type == "object" and (.used_percentage | type) == "number")
      | .used_percentage as $p
      | "\($label) \([$p, 100] | min | bar) \($p | round)%"
        + (if $p >= 100 then " limit reached" else "" end)
        + (.resets_at | if type == "number"
            then (if $p >= 100 then ", resets " else " resets " end)
              + strflocaltime(if . - $now < 86400 then "%H:%M" else "%a %H:%M" end)
            else "" end);
  (.context_window.used_percentage // null) as $pct
  | (.context_window.context_window_size // 0) as $size
  | ((.context_window.current_usage // {})
      | (.input_tokens // 0) + (.cache_creation_input_tokens // 0) + (.cache_read_input_tokens // 0)) as $used
  | [ ([ (.model.display_name // "?"),
         (.effort.level // empty),
         (if $pct == null then "context ░░░░░░░░░░ –"
          else "context \($pct | bar) \($pct | round)% (\($used | short) of \($size | short))" end)
       ] | join("  ")),
      (.rate_limits | objects
        | (.five_hour | window("5h")), (.seven_day | window("7d")), (.spend_limit | window("spend")))
    ]
  | join("   ")
'
