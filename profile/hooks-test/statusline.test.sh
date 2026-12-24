#!/usr/bin/env bash
# Offline checks for the status line and the sub-agent panel rows.
# shellcheck source=harness.sh
source "$(dirname -- "${BASH_SOURCE[0]}")/harness.sh" || exit 1

statusline=$1/claude-statusline
subagent=$1/claude-subagent-statusline

out=$(printf '%s' '{"model":{"display_name":"Opus 5"},"effort":{"level":"high"},"context_window":{"context_window_size":1000000,"used_percentage":29.3,"current_usage":{"input_tokens":32,"cache_creation_input_tokens":9961,"cache_read_input_tokens":283000}}}' | "$statusline")
[[ "$out" = "Opus 5  high  context ▓▓░░░░░░░░ 29% (293k of 1M)" ]] || fail "unexpected status line: $out"
out=$(printf '%s' '{"model":{"display_name":"Haiku 4.5"},"context_window":{"context_window_size":200000,"used_percentage":null,"current_usage":null}}' | "$statusline")
[[ "$out" = "Haiku 4.5  context ░░░░░░░░░░ –" ]] || fail "unexpected empty status line: $out"

base='"model":{"display_name":"Opus 5"},"context_window":{"context_window_size":1000000,"used_percentage":10,"current_usage":{}}'
out=$(printf '{%s,"rate_limits":{"five_hour":{"used_percentage":42,"resets_at":1700010000},"seven_day":{"used_percentage":58.6,"resets_at":1700300000},"spend_limit":{"used_percentage":137.5,"resets_at":1700010000}}}' "$base" |
  TZ=UTC STATUSLINE_NOW=1700000000 "$statusline")
[[ "$out" = 'Opus 5  context ▓░░░░░░░░░ 10% (0k of 1M)   5h ▓▓▓▓░░░░░░ 42% resets 01:00   7d ▓▓▓▓▓░░░░░ 59% resets Sat 09:33   spend ▓▓▓▓▓▓▓▓▓▓ 138% limit reached, resets 01:00' ]] ||
  fail "unexpected usage-window status line: $out"
out=$(printf '{%s,"rate_limits":{"five_hour":{"used_percentage":"42","resets_at":1700010000},"seven_day":{"used_percentage":100}}}' "$base" | "$statusline")
[[ "$out" = 'Opus 5  context ▓░░░░░░░░░ 10% (0k of 1M)   7d ▓▓▓▓▓▓▓▓▓▓ 100% limit reached' ]] || fail "unexpected partial usage-window status line: $out"
for limits in '' ',"rate_limits":{}' ',"rate_limits":[]'; do
  out=$(printf '{%s%s}' "$base" "$limits" | "$statusline")
  [[ "$out" = 'Opus 5  context ▓░░░░░░░░░ 10% (0k of 1M)' ]] || fail "usage windows shown without rate_limits ($limits): $out"
done

out=$(printf '%s' '{"columns":80,"tasks":[{"id":"a1","status":"running","description":"Investigate flake input bump","name":"sonnet","startTime":1999999991000,"model":"claude-sonnet-5-20250929","effort":"high","tokenCount":523}]}' |
  SUBAGENT_STATUSLINE_NOW=2000000000 "$subagent")
[[ "$out" = '{"id":"a1","content":"sonnet  Investigate flake input bump           sonnet-5 high · 9s · ↓ 523 tokens"}' ]] ||
  fail "unexpected running row: $out"

out=$(printf '%s' '{"columns":80,"tasks":[{"id":"a2","status":"completed","description":"Count .nix files under home/terminal","startTime":1789623601537,"model":"claude-haiku-4-5-20251001","tokenCount":11653}]}' |
  "$subagent")
[[ "$out" = '{"id":"a2","content":"Count .nix files under home/terminal                  haiku-4-5 · ↓ 11.7k tokens"}' ]] ||
  fail "unexpected completed row: $out"

out=$(printf '%s' '{"columns":80,"tasks":[{"id":"a3","status":"running","description":"starting up"}]}' | "$subagent")
[[ -z "$out" ]] || fail "row emitted without a model: $out"

out=$(printf '%s' '{"columns":40,"tasks":[{"id":"a4","status":"completed","description":"A very long description that will not fit in the row at all","model":"claude-opus-5","tokenCount":1234567}]}' |
  "$subagent")
[[ "$out" = '{"id":"a4","content":"A very long desc… opus-5 · ↓ 1.2M tokens"}' ]] ||
  fail "unexpected truncated row: $out"

out=$(printf '%s' '{"tasks":[{"id":"a5","model":"claude-opus-5"},{"id":"a6","status":"running","description":"x","startTime":1999999991000,"model":"claude-sonnet-5","tokenCount":1}]}' |
  SUBAGENT_STATUSLINE_NOW=2000000000 "$subagent")
(($(printf '%s\n' "$out" | wc -l) == 2)) || fail "unexpected row count: $out"
printf '%s\n' "$out" | sed -n '1p' | grep -qF '{"id":"a5","content":"                                                             opus-5 · ↓ 0 tokens"}' ||
  fail "unexpected row without columns or start time: $out"
printf '%s\n' "$out" | sed -n '2p' | grep -qF '{"id":"a6","content":"x                                                     sonnet-5 · 9s · ↓ 1 tokens"}' ||
  fail "unexpected running row without columns: $out"
