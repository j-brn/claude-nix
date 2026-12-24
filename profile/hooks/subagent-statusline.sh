# Sub-agent panel rows: model, effort, runtime and tokens per task.

jq -c --arg now "${SUBAGENT_STATUSLINE_NOW:-}" '
  def short: if . >= 999950 then "\(. / 100000 | round / 10)M" elif . >= 1000 then "\(. / 100 | round / 10)k" else tostring end;
  def modelname: sub("^claude-"; "") | sub("-[0-9]{8}$"; "");
  def duration:
    (. / 1000 | floor) as $s
    | if $s < 60 then "\($s)s" else "\($s / 60 | floor)m \($s % 60)s" end;
  ($now | if . == "" then now else tonumber end) as $now
  | (.columns // 80) as $columns
  | .tasks[]
  | select(.model)
  | ((if .name then "\(.name)  " else "" end) + (.description // "")) as $left
  | ([ ([(.model | modelname), (.effort // empty)] | join(" ")),
       (if .status == "running" and .startTime then ([$now * 1000 - .startTime, 0] | max | duration) else empty end),
       "↓ \(.tokenCount // 0 | short) tokens"
     ] | join(" · ")) as $right
  | ([$columns - ($right | length) - 1, 0] | max) as $room
  | (if ($left | length) <= $room then $left + (" " * ($room - ($left | length)))
     elif $room >= 1 then $left[0:($room - 1)] + "…"
     else "" end) as $left
  | { id, content: "\($left) \($right)" }
'
