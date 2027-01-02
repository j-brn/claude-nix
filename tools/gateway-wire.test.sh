#!/usr/bin/env bash
# Offline wire checks for cli-proxy-api routing to a fake Anthropic-format upstream, with a fake Antigravity account and no claude.ai account.
# The config comes from gateway.sh itself, so this checks the production config.
set -euo pipefail

GATEWAY=$1 UPSTREAM=$2 PRICES=$3
ROOT=$(mktemp -d)
readonly GATEWAY UPSTREAM PRICES ROOT TOKEN=test-token-not-a-secret
pids=()
cleanup() {
  ((${#pids[@]} == 0)) || kill -- "${pids[@]}" 2>/dev/null || true
  wait 2>/dev/null || true
  rm -rf -- "$ROOT"
}
trap cleanup EXIT
fail() {
  printf '%s\n' "FAIL: $*" "--- gateway log ---" >&2
  cat -- "$ROOT/gateway.log" >&2 || true
  printf '%s\n' "--- upstream requests ---" >&2
  cat -- "$ROOT/requests.jsonl" >&2 || true
  exit 1
}
mkdir -p -- "$ROOT/home"
: >"$ROOT/requests.jsonl"

python3 -I "$UPSTREAM" "$ROOT/upstream.port" "$ROOT/requests.jsonl" &
pids+=($!)
for _ in {1..100}; do
  [[ -s $ROOT/upstream.port ]] && break
  sleep 0.1
done
[[ -s $ROOT/upstream.port ]] || fail "fake upstream did not start"
upstream_port=$(<"$ROOT/upstream.port")
port=$(python3 -Ic 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')

export HOME=$ROOT/home CLAUDE_GATEWAY_PORT=$port CLAUDE_GATEWAY_HETZNER_URL=http://127.0.0.1:$upstream_port
export CLAUDE_GATEWAY_HETZNER_MODELS="zai-org/GLM-5.3 zai-org/GLM-5.3-Flash Aleph-Alpha/Bienenelfe-1 Qwen/Qwen4-35B-A3B"
export CLAUDE_GATEWAY_HETZNER_VISION_MODELS="zai-org/GLM-5.3-Flash Qwen/Qwen4-35B-A3B"
export CLAUDE_GATEWAY_HETZNER_KEY_FILE=$ROOT/hetzner-token
printf '%s\n' "$TOKEN" >"$CLAUDE_GATEWAY_HETZNER_KEY_FILE"
bash "$GATEWAY" key
KEY=$(<"$HOME/.local/state/claude-gateway/api-key")
readonly KEY
jq -n --arg url "http://127.0.0.1:$upstream_port" '{type: "antigravity", email: "a@example.com", access_token: "antigravity-token",
  refresh_token: "x", project_id: "p", expired: "2099-01-01T00:00:00Z", base_url: $url}' >"$HOME/.local/state/claude-gateway/auth/antigravity-a@example.com.json"

# The proxy reads .env from its working directory, which login must keep out of the gateway's state.
printf '%s\n' "GITSTORE_GIT_URL=$ROOT/none.git" "GITSTORE_LOCAL_PATH=$ROOT/planted" >"$HOME/.local/state/claude-gateway/.env"
! timeout 20 bash "$GATEWAY" login kimi >"$ROOT/gateway.log" 2>&1 || fail "a login without its provider succeeded"
[[ ! -e $ROOT/planted ]] || fail "login took settings from a planted .env"
rm -- "$HOME/.local/state/claude-gateway/.env"

gw() {
  local path=$1
  shift
  curl -sS --max-time 20 -H "Authorization: Bearer $KEY" -H 'content-type: application/json' \
    -H 'anthropic-version: 2023-06-01' "$@" "http://127.0.0.1:$port$path"
}
start_gateway() {
  bash "$GATEWAY" start >"$ROOT/gateway.log" 2>&1 &
  gateway=$!
  pids+=("$gateway")

  for _ in {1..200}; do
    [[ $(gw /v1/models 2>/dev/null) == *'"gemini-'* ]] && break
    kill -0 -- "$gateway" 2>/dev/null || fail "gateway exited"
    sleep 0.1
  done
  [[ $(gw /v1/models) == *'"gemini-'* ]] || fail "gateway does not list the models of the Antigravity account on $port"
}
start_gateway

request() {
  jq -nc --arg model "$1" --argjson stream "$2" \
    '{model: $model, max_tokens: 64, stream: $stream, messages: [{role: "user", content: "Hi"}]}'
}
# The gateway asks an Antigravity account for its models by itself.
requests() { jq -c 'select(.path != "/v1internal:fetchAvailableModels")' "$ROOT/requests.jsonl"; }
last() { requests | tail -n 1; }
count() { requests | wc -l; }

out=$(gw /v1/messages -d "$(request zai-org/GLM-5.3 false)") || fail "non-streaming request failed"
[[ $(count) == 1 ]] || fail "non-streaming request did not reach the upstream once"
sent=$(last)
[[ $(jq -r .method <<<"$sent") == POST ]] || fail "upstream method"
path=$(jq -r .path <<<"$sent")
[[ ${path%%\?*} == /v1/messages ]] || fail "upstream path $path"
[[ $(jq -r '.headers.authorization' <<<"$sent") == "Bearer $TOKEN" ]] || fail "upstream authorization header"
! grep -qF -- "$KEY" <<<"$sent" || fail "client key reached the upstream"
[[ $(jq -r '.body | fromjson | .model' <<<"$sent") == zai-org/GLM-5.3 ]] || fail "upstream model"
[[ $(jq -c '.usage | {input_tokens, output_tokens, cache_creation_input_tokens, cache_read_input_tokens}' <<<"$out") == \
  '{"input_tokens":11,"output_tokens":13,"cache_creation_input_tokens":7,"cache_read_input_tokens":5}' ]] ||
  fail "non-streaming usage: $out"
printf 'upstream request (non-streaming): %s\n' "$sent"

for model in zai-org/GLM-5.3-Flash Aleph-Alpha/Bienenelfe-1 Qwen/Qwen4-35B-A3B; do
  out=$(gw /v1/messages -d "$(request "$model" false)") || fail "$model request failed"
  [[ $(jq -r '.body | fromjson | .model' <<<"$(last)") == "$model" ]] || fail "upstream model for $model"
  [[ $(jq -r .content[0].text <<<"$out") == "Hello world" ]] || fail "$model answer: $out"
done

for pair in zai-org/GLM-5.3:high Aleph-Alpha/Bienenelfe-1:xhigh; do
  model=${pair%:*}
  sent_fields=$(jq -nc --arg effort "${pair##*:}" '{thinking: {type: "adaptive", display: "omitted"}, output_config: {effort: $effort}}')
  gw /v1/messages -o /dev/null -d "$(request "$model" false | jq -c --argjson f "$sent_fields" '. + $f')" ||
    fail "$model thinking request failed"
  got=$(jq -c '.body | fromjson | {thinking, output_config}' <<<"$(last)")
  [[ $got == "$sent_fields" ]] || fail "$model thinking fields: sent $sent_fields, upstream got $got"
done

# Sends a request with the given extra fields and compares the thinking and output_config that arrive; stop_sequences must arrive as sent.
expect_thinking() {
  local model=$1 fields=$2 expected=$3 stream code got

  for stream in false true; do
    code=$(gw /v1/messages -o /dev/null -w '%{http_code}' -d "$(request "$model" "$stream" | jq -c --argjson f "$fields" '. + $f')") || true
    [[ $code == 200 ]] || fail "$model with $fields, stream $stream: HTTP $code"
    got=$(jq -Sc '.body | fromjson | {model, stream} + with_entries(select(.key | IN("thinking", "output_config", "stop_sequences")))' <<<"$(last)")
    [[ $got == "$(jq -nSc --arg model "$model" --argjson stream "$stream" --argjson f "$fields" --argjson e "$expected" \
      '{$model, $stream} + ($f | with_entries(select(.key == "stop_sequences"))) + $e')" ]] ||
      fail "$model with $fields, stream $stream: expected $expected, upstream got $got"
  done
}

flash=zai-org/GLM-5.3-Flash
stop='"stop_sequences": ["</block>"]'
expect_thinking "$flash" "{$stop}" '{"thinking": {"type": "disabled"}}'
expect_thinking "$flash" "{$stop, \"output_config\": {\"effort\": \"high\"}}" '{"thinking": {"type": "disabled"}, "output_config": {"effort": "high"}}'
for fields in '{}' '{"stop_sequences": []}' '{"stop_sequences": ["x", "</block>"]}'; do
  expect_thinking "$flash" "$fields" '{}'
done
expect_thinking "$flash" "{$stop, \"thinking\": {\"type\": \"adaptive\"}}" '{"thinking": {"type": "adaptive"}}'
# The gateway turns a thinking budget into an effort for every model with declared levels.
expect_thinking "$flash" "{$stop, \"max_tokens\": 4096, \"thinking\": {\"type\": \"enabled\", \"budget_tokens\": 1024}}" \
  '{"thinking": {"type": "adaptive"}, "output_config": {"effort": "low"}}'
# The gateway removes thinking from a request that forces a tool.
for choice in '{"type": "any"}' '{"type": "tool", "name": "t"}'; do
  expect_thinking "$flash" "{$stop, \"tools\": [{\"name\": \"t\", \"input_schema\": {\"type\": \"object\"}}], \"tool_choice\": $choice}" '{}'
done
for model in zai-org/GLM-5.3 Aleph-Alpha/Bienenelfe-1 Qwen/Qwen4-35B-A3B; do
  expect_thinking "$model" "{$stop}" '{}'
done

expected=$(python3 -I "$UPSTREAM" --dump-stream zai-org/GLM-5.3 | sed -n 's/^data: //p' | jq -Ssc .)
out=$(gw /v1/messages -N -d "$(request zai-org/GLM-5.3 true)") || fail "streaming request failed"
[[ $(jq -r '.body | fromjson | .stream' <<<"$(last)") == true ]] || fail "upstream request was not streaming"
got=$(sed -n 's/^data: *//p' <<<"$out" | jq -Ssc .)
[[ $got == "$expected" ]] || fail "stream events differ: got $got, expected $expected"
[[ $(grep '^event: ' <<<"$out" | sed 's/^event: *//' | paste -sd ' ') == "$(jq -r 'map(.type) | join(" ")' <<<"$expected")" ]] ||
  fail "SSE event names differ: $out"

before=$(count)
out=$(gw /v1/messages/count_tokens -d "$(request zai-org/GLM-5.3 false | jq -c 'del(.max_tokens, .stream)')") ||
  fail "count_tokens failed"
[[ $(count) == $((before + 1)) ]] || fail "count_tokens did not reach the upstream"
path=$(jq -r .path <<<"$(last)")
[[ ${path%%\?*} == /v1/messages/count_tokens ]] || fail "count_tokens upstream path $path"
[[ $(jq -r .headers.authorization <<<"$(last)") == "Bearer $TOKEN" ]] || fail "count_tokens authorization header"
! grep -qF -- "$KEY" <<<"$(last)" || fail "client key reached the upstream on count_tokens"
[[ $(jq -r '.body | fromjson | .model' <<<"$(last)") == zai-org/GLM-5.3 ]] || fail "count_tokens upstream model"
[[ $(jq -c . <<<"$out") == '{"input_tokens":42}' ]] || fail "count_tokens answer: $out"
printf 'upstream request (count_tokens): %s\n' "$(last)"

# The odd spacing shows that everything beside a replaced block keeps its bytes.
image='{"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "iVBORw0KGgo="}}'
document='{"type": "document", "source": {"type": "base64", "media_type": "application/pdf", "data": "JVBERi0="}}'
cached='"cache_control":{"type": "ephemeral"}'
text='{"type":  "text", "text": "a \u00e9 <b>"}'
no_image='{"type":"text","text":"An image was left out here because this model cannot see images. An agent whose model sees images can look at the file."}'
no_document='{"type":"text","text":"A document was left out here because this model cannot read document blocks. Extract its text with a tool, or render its pages to images for an agent whose model sees images."}'
result() { printf '{"type": "tool_result", "tool_use_id": "t1", "content": %s}' "$1"; }

# Sends a history with the given user content on all three paths and compares the content that arrives, byte for byte.
expect_content() {
  local model=$1 content=$2 expected=$3 path stream body sent

  for path in messages:false messages:true messages/count_tokens:false; do
    stream=${path#*:}
    body='{"model": "'$model'", "max_tokens": 64, "stream": '$stream', "messages": [{"role": "user", "content": "Hi"},
      {"role": "assistant", "content": [{"type": "tool_use", "id": "t1", "name": "Read", "input": {}}]},
      {"role": "user", "content": '$content'}, {"role": "assistant", "content": "ok"}, {"role": "user", "content": "Go on"}]}'
    gw "/v1/${path%:*}" -o /dev/null -d "$body" || fail "$model request on $path failed: $content"
    sent=$(last)
    [[ $(jq -r '.path | split("?")[0]' <<<"$sent") == "/v1/${path%:*}" ]] || fail "$model request on $path did not reach the upstream"
    sent=$(jq -r .body <<<"$sent")
    [[ $sent == *'"content": '"$expected"'}, {"role": "assistant", "content": "ok"}'* ]] || fail "$model on $path: $content became $sent"
  done
}

for model in zai-org/GLM-5.3 Aleph-Alpha/Bienenelfe-1; do
  expect_content "$model" "[$image]" "[$no_image]"
  expect_content "$model" "[$text, $image, $text]" "[$text, $no_image, $text]"
  expect_content "$model" "[$(result "[$image]")]" "[$(result "[$no_image]")]"
  expect_content "$model" "[$(result "[$text, $image,  $image]"), $image]" "[$(result "[$text, $no_image,  $no_image]"), $no_image]"
  expect_content "$model" "[$document, $(result "[$document]")]" "[$no_document, $(result "[$no_document]")]"
  expect_content "$model" "[$text, ${image%\}},$cached}]" "[$text, ${no_image%\}},$cached}]"
  expect_content "$model" "[$(result '"type: image"'), $text]" "[$(result '"type: image"'), $text]"
done

for model in zai-org/GLM-5.3-Flash Qwen/Qwen4-35B-A3B; do
  expect_content "$model" "[$image, $document, $(result "[$image, $document]")]" "[$image, $no_document, $(result "[$image, $no_document]")]"
done

history=$(request zai-org/GLM-5.3 false | jq -c --argjson image "$image" '.messages[0].content = [$image]')
for _ in 1 2; do gw /v1/messages -o /dev/null -d "$history" || fail "repeated request failed"; done
[[ $(requests | tail -n 2 | jq -r .body | sort -u | wc -l) == 1 ]] || fail "the same history gave two different bodies"

before=$(count)
code=$(gw /v1/messages/count_tokens -o "$ROOT/claude-count.out" -w '%{http_code}' -d "$(request claude-sonnet-5-5 false | jq -c 'del(.max_tokens, .stream)')") || true
[[ $(count) == "$before" ]] || fail "claude-sonnet-5-5 count_tokens reached the upstream"
[[ $code =~ ^[45] ]] || fail "claude-sonnet-5-5 count_tokens answered $code"
printf 'claude-sonnet-5-5 count_tokens: HTTP %s %s\n' "$code" "$(<"$ROOT/claude-count.out")"

before=$(count)
code=$(gw /v1/messages -o "$ROOT/claude.out" -w '%{http_code}' -d "$(request claude-sonnet-5-5 false)") || true
[[ $(count) == "$before" ]] || fail "claude-sonnet-5-5 reached the upstream"
[[ $code =~ ^[45] ]] || fail "claude-sonnet-5-5 answered $code: $(<"$ROOT/claude.out")"
printf 'claude-sonnet-5-5: HTTP %s %s\n' "$code" "$(<"$ROOT/claude.out")"

listed() { gw /v1/models | jq -r ".data[].id"; }
antigravity_requests() { requests | grep -c "Bearer antigravity-token" || true; }

# Antigravity serves claude-sonnet-4-6 too, but Claude names go only to Claude accounts.
# The Anthropic-format list shows its other models under their plain names, not disguised as claude-fable-5-dd-<reversed>.
# The gateway still takes the disguised form, so that is asked for as well.
out=$(listed)
antigravity_model=$(grep -m 1 "^gemini-" <<<"$out") || fail "no Antigravity model is listed under its plain name: $out"
! grep -q "^claude-" <<<"$out" || fail "names starting with claude- are listed without a Claude account: $out"
gw /v1/messages -o /dev/null -d "$(request "$antigravity_model" true)" || true
[[ $(antigravity_requests) != 0 ]] || fail "the Antigravity account does not reach the upstream"
before=$(antigravity_requests)
code=$(gw /v1/messages -o /dev/null -w "%{http_code}" -d "$(request claude-sonnet-4-6 false)") || true
[[ $code =~ ^[45] ]] || fail "claude-sonnet-4-6 without a Claude account answered $code"

# The running gateway reloads its config by itself.
cat >>"$HOME/.local/state/claude-gateway/config.yaml" <<EOF
  - api-key: "claude-account"
    base-url: "http://127.0.0.1:$upstream_port"
    models:
      - name: "claude-sonnet-4-6"
EOF
for _ in {1..100}; do
  ! listed | grep -qx claude-sonnet-4-6 || break
  sleep 0.1
done
[[ $(listed | grep claude-) == claude-sonnet-4-6 ]] || fail "Claude models beside a Claude account: $(listed)"

for stream in false true; do
  gw /v1/messages -o /dev/null -d "$(request claude-sonnet-4-6 "$stream")" || fail "claude-sonnet-4-6 request failed"
  [[ $(jq -r .headers.authorization <<<"$(last)") == "Bearer claude-account" ]] || fail "claude-sonnet-4-6 did not reach the Claude account"
done
blocks="[$image, $document, $(result "[$image, $document]")]"
expect_content claude-sonnet-4-6 "$blocks" "$blocks"
: >"$ROOT/requests.jsonl.fail"
sent=$(count)

for path in /v1/messages /v1/messages/count_tokens; do
  for model in claude-sonnet-4-6 claude-fable-5-dd-6-4-tennos-edualc; do
    for stream in false true; do
      code=$(gw "$path" -o /dev/null -w "%{http_code}" -d "$(request "$model" "$stream")") || true
      [[ $code =~ ^[45] ]] || fail "$model answered $code on $path after its Claude account failed"
    done
  done
done
[[ $(count) != "$sent" ]] || fail "the failing Claude account was not asked"
[[ $(antigravity_requests) == "$before" ]] || fail "claude-sonnet-4-6 reached Antigravity"

# A take-back ends the cooldown of an account, and a stream that is already running goes on.
takeback=$HOME/.local/state/claude-gateway/takeback
antigravity_code() { gw /v1/messages -o /dev/null -w "%{http_code}" -d "$(request "$antigravity_model" true)"; }
streamed_text() { sed -n 's/^data: *//p' "$ROOT/stream.out" | jq -j 'select(.type == "content_block_delta") | .delta.text // empty'; }
rm -- "$ROOT/requests.jsonl.fail"
: >"$ROOT/requests.jsonl.hold"
gw /v1/messages -N --max-time 60 -o "$ROOT/stream.out" -d "$(request "$antigravity_model" true | jq -c '.messages[0].content = "Wait"')" &
stream=$!
pids+=("$stream")
for _ in {1..100}; do
  ! grep -qs Hello "$ROOT/stream.out" || break
  sleep 0.1
done
[[ $(streamed_text) == Hello ]] || fail "the slow stream did not start"

: >"$ROOT/requests.jsonl.fail"
code=$(antigravity_code) || true
[[ $code == 429 ]] || fail "the Antigravity account at its limit answered $code"
rm -- "$ROOT/requests.jsonl.fail"
before=$(antigravity_requests)
code=$(antigravity_code) || true
[[ $code == 429 && $(antigravity_requests) == "$before" ]] || fail "the Antigravity account is not in cooldown: HTTP $code"

mkdir -- "$takeback"
# The first two sort before the account, so the poll that takes the account back has already seen them.
: >"$takeback/antigravity-0.json"
: >"$takeback/antigravity-0.json.tmp"
: >"$takeback/antigravity-a@example.com.json"
for _ in {1..100}; do
  [[ -e $takeback/antigravity-a@example.com.json ]] || break
  sleep 0.1
done
left=("$takeback"/*)
[[ ${left[*]##*/} == "antigravity-0.json antigravity-0.json.tmp" ]] || fail "files after the take-back: ${left[*]##*/}"
# The slow stream still runs here, since its successful end would clear the cooldown too.
code=$(antigravity_code) || true
[[ $code == 200 && $(antigravity_requests) == $((before + 1)) ]] || fail "the Antigravity account is not used after the take-back: HTTP $code"
[[ $(streamed_text) == Hello ]] || fail "the slow stream ended early"
rm -- "$ROOT/requests.jsonl.hold"
wait "$stream" || fail "the take-back cut the running stream"
[[ $(streamed_text) == "Hello world" ]] || fail "the running stream lost text: $(<"$ROOT/stream.out")"
grep -q "^event: message_stop" "$ROOT/stream.out" || fail "the running stream did not complete: $(<"$ROOT/stream.out")"
[[ ! -e $HOME/.local/state/claude-gateway-usage ]] || fail "usage was recorded although the statistics are off"
table=$(bash "$GATEWAY" stats) || fail "stats without data failed"
[[ $table == "No usage is recorded. Statistics are off unless claude.gateway.stats.enable is set." ]] || fail "stats without data: $table"

# With the statistics on, each call to an upstream gives one line. The config still says usage-statistics-enabled: false.
kill -- "$gateway"
wait "$gateway" || true
began=$(date +%s)
export CLAUDE_GATEWAY_STATS=1
start_gateway
raw=$HOME/.local/state/claude-gateway-usage/raw
session=0a1b2c3d-0000-4000-8000-000000000002
disguised=claude-fable-5-dd-$(jq -rn --arg model "$antigravity_model" '$model | explode | reverse | implode')
usage_lines() { cat -- "$raw"/*.jsonl 2>/dev/null; }
# Sends a request as Claude Code does, with its session id and maybe an agent id in the metadata, and prints the HTTP status.
session_request() {
  gw /v1/messages -o /dev/null -w "%{http_code}" -d "$(request "$1" "$2" | jq -c --arg text "$3" --arg session "$4" --arg agent "${5:-}" \
    '.messages[0].content = $text | .metadata.user_id = ({device_id: "d", session_id: $session, agent_id: $agent} | tojson)')" || true
}
wait_for_lines() {
  for _ in {1..100}; do
    [[ $(usage_lines | wc -l) -lt $1 ]] || return 0
    sleep 0.1
  done
  fail "$1 lines of usage expected: $(usage_lines)"
}

codes=$(session_request zai-org/GLM-5.3 false Hi "$session")
codes+=" $(session_request zai-org/GLM-5.3 true Hi "$session" agent-text)"
codes+=" $(gw /v1/messages -o /dev/null -w "%{http_code}" -d "$(request "$disguised" true)")"
codes+=" $(session_request "$antigravity_model" true Odd "$session-client-text")"
: >"$ROOT/requests.jsonl.fail"
codes+=" $(session_request zai-org/GLM-5.3 false Hi "$session")"
rm -- "$ROOT/requests.jsonl.fail"
[[ $codes == "200 200 200 200 429" ]] || fail "HTTP statuses with the statistics on: $codes"
wait_for_lines 5
glm='{"t":true,"auth":"claude:apikey:<hash>","provider":"claude","model":"zai-org/GLM-5.3",'
gemini='{"t":true,"auth":"antigravity-a@example.com.json","provider":"antigravity","model":"'$antigravity_model'",'
expected=$glm'"in":11,"out":13,"cr":5,"cw":7,"un":0,"sid":"claude:'$session'","ok":true}
'$glm'"in":11,"out":13,"cr":5,"cw":7,"un":0,"sid":"claude:'$session'","ok":true}
'$gemini'"in":7,"out":15,"cr":4,"cw":0,"un":0,"sid":"","ok":true}
'$gemini'"in":0,"out":0,"cr":0,"cw":0,"un":30,"sid":"","ok":true}
'$glm'"in":0,"out":0,"cr":0,"cw":0,"un":0,"sid":"claude:'$session'","ok":false}'
got=$(usage_lines | jq -c --argjson from "$began" '.t |= (. >= $from and . <= now) | .auth |= sub("^claude:apikey:[0-9a-f]+$"; "claude:apikey:<hash>")')
[[ $got == "$expected" ]] || fail "usage lines: $(usage_lines)"
! grep -rqF -e "$KEY" -e "$TOKEN" -e antigravity-token -- "${raw%/raw}" || fail "a key or token reached the usage files"
names=("$raw"/*)
[[ ${names[*]##*/} == "$(usage_lines | jq -rs 'map(.t | strftime("%F.jsonl")) | unique | join(" ")')" ]] || fail "names of the usage files: ${names[*]##*/}"
[[ $(stat -c %a -- "$raw" "$raw"/*.jsonl | sort -u | paste -sd ' ') == "600 700" ]] || fail "modes of the usage files"

# Failed writes are logged once and lose their records, and the next line stands on its own.
file=${names[-1]} before=$(usage_lines | wc -l)
mv -- "$file" "$ROOT/usage.jsonl"
ln -s -- /dev/full "$file"
for _ in 1 2; do [[ $(session_request "$antigravity_model" true Hi "$session") == 200 ]] || fail "a failed usage write stopped a request"; done
for _ in {1..100}; do
  ! grep -q "usage statistics: " "$ROOT/gateway.log" || break
  sleep 0.1
done
mv -- "$ROOT/usage.jsonl" "$file"
last_session=0a1b2c3d-0000-4000-8000-000000000003
[[ $(session_request "$antigravity_model" true Hi "$last_session") == 200 ]] || fail "request after a failed usage write"
for _ in {1..100}; do
  ! usage_lines | grep -q "$last_session" || break
  sleep 0.1
done
[[ $(grep -c "usage statistics: " "$ROOT/gateway.log") == 1 ]] || fail "failed usage writes were not logged once"
# On a slow machine the second line can still find the restored file, so there are one or two after the empty one.
usage_lines | tail -n "+$((before + 1))" | jq -Rse --arg last "claude:$last_session" 'split("\n")
  | .[0] == "" and .[-1] == "" and (.[1:-1] | map(fromjson.sid) | .[-1] == $last and length <= 2)' >/dev/null ||
  fail "lines after a failed usage write: $(usage_lines)"

# The records and the limits of a Claude account go through claude-gateway-stats to the table, the report and a real service.
kill -- "$gateway"
wait "$gateway" || true
state=$HOME/.local/state/claude-gateway
mkdir -p -- "$ROOT/bin" "$HOME/.claude/projects/-demo"
: >"$HOME/.claude/projects/-demo/$session.jsonl"
jq -n '{type: "claude", email: "b@example.com", access_token: "claude-token", expired: "2099-01-01T00:00:00Z"}' >"$state/auth/claude-b.json"
cat >"$ROOT/bin/curl" <<EOF
#!$BASH
[[ \$(cat) == *claude-token ]] || exit 22
printf '%s\n200' '{"limits": [{"kind": "session", "percent": 42, "resets_at": "2099-01-01T00:00:00Z"}]}'
EOF
chmod +x -- "$ROOT/bin/curl"
start_gateway
PATH=$ROOT/bin:$PATH CLAUDE_GATEWAY_CLAUDE_VERSION=9.8.7 bash "$GATEWAY" watch || fail "the look at the limits failed"

printf 'service-token\n' >"$ROOT/service-token"
claude-usage-hub --listen 127.0.0.1:0 --metrics-listen 127.0.0.1:0 --state-dir "$ROOT/hub" \
  --token-hash="laptop=$(printf service-token | sha256sum | cut -d ' ' -f 1)" 2>"$ROOT/hub.log" &
pids+=($!)
for _ in {1..100}; do
  ! grep -qs "listening on" "$ROOT/hub.log" || break
  sleep 0.1
done
hub_port=$(sed -n 's/.* listening on //p' "$ROOT/hub.log") metrics_port=$(sed -n 's/.* metrics on //p' "$ROOT/hub.log")
claude-gateway-stats tick --usage "$state-usage" --state "$state-stats" --projects "$HOME/.claude/projects" --prices "$PRICES" --report "$state-report" \
  --url "http://127.0.0.1:$hub_port" --token-file "$ROOT/service-token" 2>"$ROOT/tick.log" || fail "the tick failed: $(<"$ROOT/tick.log")"
[[ ! -s $ROOT/tick.log ]] || fail "messages of the tick: $(<"$ROOT/tick.log")"

metrics=$(curl -sS --max-time 20 "http://127.0.0.1:$metrics_port/metrics")
expect_metric() { grep -qxF -- "$1" <<<"$metrics" || fail "the service lacks: $1"$'\n'"$metrics"; }
expect_metric 'claude_limit_percent{account="b@example.com",limit="5-hour"} 42'
expect_metric 'claude_limit_resets_at_seconds{account="b@example.com",limit="5-hour"} 4070908800'
table=$(bash "$GATEWAY" stats 7d --by account)
# Prints the sums of the records whose auth starts with a text, in the order of the table.
counts() { usage_lines | jq -rs --arg auth "$1" 'map(select(.auth | startswith($auth)) | [.in, .out, .cr, .cw, .un, 1]) | transpose | map(add) | join(" ")'; }

for account in "hetzner 0.00 claude:apikey: zai-org/GLM-5.3" "a@example.com ? antigravity-a@ $antigravity_model"; do
  read -r label cost auth model <<<"$account"
  sums=$(counts "$auth")
  [[ $(awk -v label="$label" '$1 == label { print $2, $3, $4, $5, $6, $7, $8 }' <<<"$table") == "$sums $cost" ]] || fail "$label should have $sums $cost:"$'\n'"$table"
  expect_metric "claude_usage_tokens{window=\"7d\",machine=\"laptop\",account=\"$label\",model=\"$model\",kind=\"input\"} ${sums%% *}"
done
# The table rounds so few tokens to 0.00; the service shows that they have a price.
expect_metric 'claude_usage_cost_usd{window="7d",machine="laptop",account="hetzner",model="zai-org/GLM-5.3"} 0.000090'
grep -q "^-demo " "$state-report/stats.txt" || fail "the report lacks the project: $(<"$state-report/stats.txt")"
grep -q "^Service: last synced 2" "$state-report/stats.txt" || fail "the report lacks the sync: $(<"$state-report/stats.txt")"
! grep -rqF -e claude-token -e service-token -- "$state"-{usage,stats,report} "$ROOT/hub" || fail "a token reached the statistics"
echo "gateway wire checks passed"
