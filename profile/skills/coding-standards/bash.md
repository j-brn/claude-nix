# Bash

Target Bash 5. Reach for a real language, Python with the standard library only, once a script passes roughly 100 lines or needs a data structure beyond an array or an associative array. The repository's own documented standards and its `shellcheck`/`shfmt` configuration win over this file; follow nearby scripts first, and prefer `writeShellApplication` (which sets `errexit`/`nounset`/`pipefail` and runs shellcheck at build time) over a hand-written script where the repository is Nix-based.

## Rules

### Safety and quoting
- Quote every expansion: `"${var}"`, `"$(cmd)"`, `"$@"`; never bare `$*`.
- `[[ ]]` for conditionals, not `[ ]`; `(( ))` for arithmetic comparisons, not `[[ $a > $b ]]` (that's a string compare).
- Arrays for lists and command flags: `flags=(--foo --bar); cmd "${flags[@]}"`.
- Globs as `./*`, not bare `*`, so a filename starting with `-` isn't parsed as a flag.
- `--` before a positional argument that could start with `-` (`cp -- "$file" "$target"`).
- `read` always with `-r`; read null-delimited output with `IFS= read -r -d ''` from `find -print0`, never by parsing `ls`.
- `local var; var=$(cmd)` as two statements, never `local var=$(cmd)` on one line, which masks `cmd`'s exit status (BashPitfalls #27).
- `cd ... || exit` (or `|| return`), always; a failed `cd` that isn't checked leaves the rest of the script running in the wrong directory.
- No `eval`, no `bash -c` with untrusted or interpolated input.
- `$(...)`, never backticks; `(( ))`/`$(( ))` for arithmetic, never `let`/`expr`/`$[ ]`.

### Control flow
- One blank line before an `if`, `for`, `while`, or `case`, or before the comment attached to it, unless the statement opens its block or continues the line above (`elif`/`else`, a `case` pattern). A block's closing `fi`/`done`/`esac` is followed directly by the next plain statement, except the function's final `return`.
- One blank line after a run of `local` declarations, unless the block ends there. One blank line before the function's final `return`, even after a closing `fi`/`done`/`esac`, unless it is the only statement in the body.
- Use a guard clause and an early `return` (inside a function) or `exit` (at the top level) instead of nesting the rest of the script inside an `if`.
- Use a `case` statement instead of an `if`/`elif` chain when every branch tests the same value.

### Structure
- `#!/usr/bin/env bash` as the shebang, since NixOS has no `/bin/bash`; skip it when Nix wraps the script (`writeShellApplication`), which supplies its own.
- `set -euo pipefail` at the top by default, though it's a contested default (BashFAQ/105) with real gaps around conditions, pipelines and `local` (see Detail); still check the exit status of a command whose failure the script must react to explicitly (`if ! cmd; then …`).
- `mktemp` for every temp file or directory, paired with `trap 'rm -rf -- "$tmp"' EXIT`; never a predictable path under `/tmp`.
- `command -v`, not `which`, to check whether a command exists.
- `printf '%s\n' "$var"`, not `echo`, for anything that isn't a fixed literal string.
- `getopts` for short flags, or a `while`/`case` loop for long ones, plus a `usage()` function.
- `find ... -exec ... {} +` or `-print0 | xargs -0`; never loop over `$(ls ...)` or unquoted globs from a variable.
- Functions defined near the top, `main "$@"` as the script's last line for anything with more than one function.
- Errors to `>&2`, ideally through an `err()` helper; don't mix diagnostic output into stdout a caller might capture.

### Naming and safety of secrets
- `lower_snake_case` for functions and local variables; `UPPER_SNAKE_CASE` with `readonly`/`declare -r` for constants and exported variables.
- `local` for every variable that isn't meant to leak into the caller's scope.
- No secret on a command line (visible via `ps`) or in a `set -x` trace; `umask 077` before writing a file that holds one.
- Validate an externally supplied value against an explicit pattern (`[[ $x =~ ^[a-z0-9-]+$ ]]`) before using it in a path or a command.

### Tooling
- `shellcheck` clean; a disabled check carries `# shellcheck disable=SCxxxx` plus a reason on the same or preceding line.
- `shfmt -i 2 -ci` (or the repository's shfmt flags) for formatting; `bash -n` as a fast syntax check.

### Defaults

Shell builtins and coreutils first; when it isn't enough, use the default below. A new dependency still needs a reason, and tools come from the Nix dev shell or `runtimeInputs`, never assumed on PATH; a script that also has to run outside Nix checks for an optional tool with `command -v tool >/dev/null`. Last reviewed: 2026-11.

| Job | Default | Alternative or avoid |
|---|---|---|
| JSON | `jq` | never grep/sed/awk |
| YAML | `yq` (the Go version, `yq-go`) | never grep/sed/awk |
| HTTP | `curl --fail --silent --show-error` | — |
| Args | `getopts` | — |
| Temp files | `mktemp` + `trap` | — |
| Lint and format | shellcheck, shfmt | — |
| Tests | bats | — |

## Detail

### Naming and layout

Executable scripts get a `.sh` extension only if that's the repository's convention; a script meant to be sourced as a library, never run directly, is `.sh` and not marked executable (Google Shell Style Guide). A file header comment states what the script does and how to invoke it; a function header comment states its globals, arguments, outputs, and return value when any of those aren't obvious from the name and signature:

```bash
#!/usr/bin/env bash
#
# Sync the local cache directory with the remote mirror.
# Usage: sync_cache.sh <remote-url> <local-dir>
set -euo pipefail

# sync_dir mirrors $1 (a URL) into $2 (a local directory).
# Globals: none.
# Returns: rsync's exit status.
sync_dir() {
  local url=$1 dest=$2

  rsync -a --delete -- "$url" "$dest"
}
```

Constants and anything exported to child processes are `UPPER_SNAKE_CASE` and `readonly`; everything else, including function names, is `lower_snake_case`. Declare every function-local variable with `local`; an undeclared variable inside a function is global by default and can silently shadow or overwrite a caller's variable of the same name.

### Functions, arguments and output

A function's inputs are its positional parameters (`$1`, `$2`, ...), not global variables it happens to read; that keeps it callable from more than one place without tracking hidden state:

```bash
# bad: reads a global the caller must remember to set first
process() {
  echo "processing ${TARGET_FILE}"
}

# good: takes its input as an argument
process() {
  local file=$1

  printf '%s\n' "processing ${file}"
}
```

A function's output is stdout, meant to be captured with `$(...)`; anything diagnostic (progress, warnings) goes to stderr so a caller capturing the function's real output doesn't also capture noise:

```bash
err() {
  printf '%s\n' "$*" >&2
}

fetch_version() {
  local url=$1
  local result

  if ! result=$(curl -fsS -- "$url"); then
    err "fetch_version: curl failed for ${url}"
    return 1
  fi
  printf '%s\n' "$result"
}
```

A function's return status is its success/failure signal; use it, rather than a printed sentinel string, and check it at the call site with `if ! fn; then …` rather than inspecting `$?` separately.

### Error handling

`set -euo pipefail` catches an unchecked failing command, an unset variable, and a failure hiding partway through a pipeline, but it has real gaps documented in BashPitfalls #60: `errexit` doesn't fire for a command that's part of an `if`/`while` condition or an `&&`/`||` list, and it is off for the whole body of a function called from an `if`, `&&`, `||` or `!` context, not only for its last command. A pipeline ending in `grep -q`/`head` can also exit early and send the earlier stages a `SIGPIPE`, which `pipefail` then reports as a failure even though the pipeline did what was asked. Because of these gaps, `set -euo pipefail` is a floor, not a substitute for checking a command whose failure the script actually needs to react to:

```bash
set -euo pipefail

# errexit won't stop the script here even if cmd fails,
# because cmd sits inside an if-condition
if cmd; then
  echo "ok"
fi

# so check explicitly when the failure needs a specific response
if ! cmd; then
  err "cmd failed"
  exit 1
fi
```

`local var=$(cmd)` masks `cmd`'s exit status, because the exit status `$?` after that line reflects the `local` builtin, not `cmd` (BashPitfalls #27):

```bash
# bad: local's own exit status hides cmd's failure
local result=$(risky_cmd) || err "risky_cmd failed"

# good: declare and assign separately
local result

result=$(risky_cmd) || { err "risky_cmd failed"; return 1; }
```

Capture `PIPESTATUS` immediately after a pipeline if any stage but the last needs its own exit status checked; the array is overwritten by the very next command, including a comparison.

### Concurrency: background jobs, wait, traps

Start a background job with `&`, and wait for it explicitly with `wait`; a script that exits without waiting for a background job it depends on races its own cleanup against work that hasn't finished:

```bash
process_a &
pid_a=$!
process_b &
pid_b=$!

wait "$pid_a"
wait "$pid_b"
```

`trap` runs cleanup on any exit the shell can handle (not SIGKILL), including a signal or an `errexit`-triggered exit; register it right after creating whatever it releases, the same way a `defer` follows a resource acquisition in other languages:

```bash
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT

# ... use "$tmp" ...
```

A trap on `EXIT` alone also fires for a normal, successful exit, so it's the right place for unconditional cleanup; add `INT`/`TERM` explicitly only when the script needs to do something different on an interrupt versus a normal exit (for example, printing a distinct message).

### Resource handling

Pipe a command's output into a `while read` loop through process substitution, not a pipe, because a pipe runs the loop in a subshell and any variable the loop sets is gone the moment the loop ends (BashPitfalls #8):

```bash
# bad: count is always 0 after the loop; the pipe put it in a subshell
count=0
find . -name '*.log' | while read -r file; do
  count=$((count + 1))
done
printf '%s\n' "$count"

# good: process substitution keeps the loop in the current shell
count=0
while IFS= read -r -d '' file; do
  count=$((count + 1))
done < <(find . -name '*.log' -print0)
printf '%s\n' "$count"
```

Never read and write the same file within one pipeline; the shell can truncate the file for the write end before the read end has consumed it (BashPitfalls #12). Write to a temp file and `mv` it into place instead:

```bash
# bad: the shell truncates file.txt before sort starts, so the input is always lost
sort file.txt > file.txt

# good
tmp=$(mktemp file.txt.XXXXXX)
trap 'rm -f -- "$tmp"' EXIT
chmod --reference=file.txt -- "$tmp"
sort file.txt > "$tmp" && mv -- "$tmp" file.txt
```

`mktemp` creates the file with mode 0600, so the `chmod` copies the original's mode before the `mv`. A second `trap … EXIT` replaces the first, so a script keeps one EXIT trap and adds each path to one cleanup function.

### Testing

Run `bash -n script.sh` as a fast syntax check before anything else. Run `shellcheck` on every script; treat a warning as something to fix, not silence, unless it's a false positive, and then disable only that specific check with a comment explaining why:

```bash
# The file is written at install time and is not in the repository.
# shellcheck disable=SC1090
source "${config_dir}/env.sh"
```

For anything beyond a trivial script, use `bats` (Bash Automated Testing System), the default test runner; it gives Bash scripts a real test runner with setup/teardown and readable assertions, instead of a hand-rolled comparison of captured output.

### Performance

Prefer a builtin over spawning an external process inside a loop: `${var//pattern/repl}` and `${var#prefix}`/`${var%suffix}` parameter expansion instead of `sed`, `[[ $var =~ regex ]]` instead of `grep` for a single string, arithmetic `(( ))` instead of `expr`. Each external command inside a loop forks a new process, which dominates the runtime of a script that otherwise does almost no work per iteration.

### Security pitfalls

`eval` and `bash -c "$string"` execute their argument as shell code, so any part of that string coming from outside the script (an argument, an environment variable, a file's contents) is an arbitrary-command-execution vector the moment it contains `;`, `` ` ``, `$(...)`, or similar:

```bash
# bad: a filename containing "; rm -rf ~" runs that command
eval "process $filename"

# good: pass the value as an argument, no shell re-interpretation
process "$filename"
```

A value on the command line is visible to every other user on the machine via `ps`, and appears in `set -x`/`xtrace` output if the script has tracing on; pass a secret through an environment variable, a file with restrictive permissions, or a pipe instead, and set `umask 077` before creating any file meant to hold one. Validate an externally supplied string against an explicit allowed pattern before it reaches a path or a command argument:

```bash
# bad: user_id flows straight into a path with no validation
rm -rf -- "/var/data/${user_id}"

# good: reject anything that isn't the expected shape first
if [[ ! $user_id =~ ^[a-z0-9-]+$ ]]; then
  err "invalid user id: ${user_id}"
  exit 1
fi
rm -rf -- "/var/data/${user_id}"
```

### Dependencies

A NixOS-run script can't assume a tool is on `PATH`; either declare it as a `runtimeInputs` entry to `writeShellApplication`, or check for it explicitly with `command -v tool >/dev/null || { err "tool not found"; exit 1; }` near the top of the script.

### Tooling

Run these through the project's toolchain, typically `nix develop --command <tool> …`, or rely on `writeShellApplication`'s build-time shellcheck where the script is built that way:

- `shfmt -i 2 -ci -d script.sh` (or the repository's shfmt flags) — formatting check.

### Default libraries

`jq` parses JSON reliably where `grep`/`sed`/`awk` break on nesting, whitespace, or escaping; never reach for a text tool on JSON.

`yq` here means the Go rewrite (`yq-go`), not the older Python wrapper around `jq`; check which one a repository's lockfile pins before relying on its flags.

### Anti-patterns

```bash
# bad: word-splits and glob-expands the output of ls, breaks on spaces and dashes
for f in $(ls *.txt); do
  echo "$f"
done

# good: glob directly, quote the expansion
for f in ./*.txt; do
  printf '%s\n' "$f"
done
```

```bash
# bad: unquoted expansion breaks on a filename with a space
cp $file $target

# good
cp -- "$file" "$target"
```

```bash
# bad: dirname's output isn't checked, and word-splitting can break a path with spaces
cd $(dirname $f)

# good
cd -P -- "$(dirname -- "$f")" || exit
```

```bash
# bad: string comparison, not numeric; "10" < "9" as strings
if [[ $count > $limit ]]; then
  echo "over limit"
fi

# good: arithmetic context for numbers
if (( count > limit )); then
  echo "over limit"
fi
```

## Review checklist

**Hard violations**
- An unquoted expansion of a variable, command substitution, or `$@`.
- `$(ls ...)` parsed instead of a glob or `find -print0`.
- `local var=$(cmd)` on one line, masking `cmd`'s exit status.
- `eval` or `bash -c` given a string built even partly from outside input.
- A secret passed as a command-line argument, or exposed by `set -x` tracing.
- A temp file at a predictable path instead of `mktemp`, or a `mktemp` path with no `trap ... EXIT` cleanup.
- `cd` with no `|| exit`/`|| return` on failure.
- A `while read` loop fed through a pipe when it needs to set a variable the caller reads afterward (should use process substitution).
- A file read and written by the same pipeline (should write to a temp file and `mv`).
- `[[ $a > $b ]]` used for a numeric comparison instead of `(( a > b ))`.
- JSON or YAML parsed with grep/sed/awk instead of `jq`/`yq`.

**Judgment calls**
- Whether the script has outgrown Bash (roughly 100 lines, or real data structures/control flow) and should move to a general-purpose language.
- Whether an explicit failure check is needed on a specific command despite `set -euo pipefail` already being on, given BashPitfalls #60's gaps around conditions and pipelines.
- Whether a `shellcheck disable` comment's stated reason actually holds for that line.
- Whether `getopts` or a `while`/`case` loop fits the script's flag set better.
- Whether a dependency belongs in `runtimeInputs` or a `command -v` check is enough for an optional tool.
- A dependency other than the Defaults table's pick, chosen for a job the table covers, without a stated reason.

## Sources

- Google Shell Style Guide: https://google.github.io/styleguide/shellguide.html
- Greg's Wiki, BashPitfalls: https://mywiki.wooledge.org/BashPitfalls
- Greg's Wiki, BashFAQ: https://mywiki.wooledge.org/BashFAQ
- ShellCheck wiki: https://www.shellcheck.net/wiki/
- GNU Bash manual: https://www.gnu.org/software/bash/manual/bash.html
- Nixpkgs `writeShellApplication`: https://nixos.org/manual/nixpkgs/unstable/#trivial-builder-writeShellApplication
- jq manual: https://jqlang.org/manual/
