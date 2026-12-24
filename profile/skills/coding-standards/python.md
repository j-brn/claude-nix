# Python

Target Python 3.12+ unless the project's `pyproject.toml` pins an older interpreter; use `type` aliases, PEP 695 generics (`def f[T](x: T) -> T`), `typing.Self`, and `@override` where the pinned version allows them. The repository's own documented standards and its `pyproject.toml`/linter and formatter configuration (ruff, black, mypy, pyright) win over this file; follow nearby code first, and let `pyproject.toml` decide which language features and dependencies are actually available.

## Rules

### Structure and style
- No bare `except:`; don't catch bare `Exception` unless re-raising or sitting at an isolation boundary.
- No `assert` for runtime validation of untrusted input; `assert` is stripped under `-O` and is for internal invariants only.
- Keep the body of a `try` minimal; put everything that isn't expected to raise outside it.
- No mutable default argument (`def f(items=[])`); default to `None` and create the mutable value inside the function.
- Never compare to `None` with `==`; use `is None`/`is not None`.
- One `for` clause and a simple condition in a comprehension; reach for a loop once it needs more.
- Iterate directly: `for k in d`, `for line in f`; don't call `.keys()` just to iterate.
- Avoid mutable module-level state; module-level constants are fine.
- Avoid metaclasses, bytecode manipulation, `__del__`, and reflection hacks unless the problem has no simpler solution.
- Put a function that works on an object's data on the class as a method, an `@classmethod` alternative constructor (`from_str`), or a dunder (`__str__`, `__eq__`) instead of a module-level helper that takes the object as its first argument; a module-level function is fine when there's no clear receiver.
- Group imports `import x` or `from pkg import module`, not individual names from a module; names from `typing` and `collections.abc` are exempt.
- Use absolute imports, not package-relative ones, except in a package that already uses relative imports.
- Order imports as standard library, then third-party, then first-party, with a blank line between groups; ruff's `I` (isort) rules enforce this when enabled.

### Control flow
- One blank line before an `if`, `for`, `while`, or `match`, or before the comment attached to it, unless the statement opens its block or continues the line above (`elif`/`else`, a `case`, an assignment, an open bracket, a decorator). The first statement after an indented block follows it directly, with no blank line, except the function's final `return`.
- One blank line after a run of local variable assignments, unless the block ends there. One blank line before the function's final `return`, even after an indented block, unless it is the only statement in the body.
- Use a guard clause and an early `return` instead of nesting the rest of a function inside an `if`.
- When the project targets 3.10+, prefer `match` over an `if`/`elif` ladder on an enum or another closed set of values, and end it with `case _ as unreachable: assert_never(unreachable)` (from `typing` on 3.11+, `typing_extensions` before) so a new member fails type checking.

### Types
- Annotate every public function's parameters and return type.
- Built-in generics: `list[str]`, `dict[str, int]`, `type[C]`; not `typing.List`/`typing.Dict`.
- `X | Y`, `X | None` (`None` last); not `typing.Optional`/`typing.Union`.
- Accept abstract types as parameters (`Iterable`, `Sequence`, `Mapping` from `collections.abc`); return concrete types (`list`, `dict`).
- Avoid a union of unrelated types (`int | str`) as a return type; `X | None` for a value that may legitimately be absent is fine.
- `object` for "any value accepted"; `Any` only when the type system can't express the shape.
- Give an ID, a unit, an amount of money, or a validated string its own type when it crosses a function boundary or could be confused with a same-typed parameter: `typing.NewType` for a zero-cost distinction, or a `@dataclass(frozen=True, slots=True)` with `__post_init__` validation only when the type has an invariant to check; `enum.StrEnum` for a closed set of strings, `datetime.timedelta` over a bare number of seconds. Money is never a `float`: integer minor units or `decimal.Decimal`. Never give two parameters of the same primitive type different meanings.

### Resources, errors, logging
- `with` for every file, lock, or connection; never a bare `open()`/`acquire()` without a matching close.
- Prefer `pathlib.Path` over `os.path` for filesystem paths.
- An explicit `encoding="utf-8"` on every text-mode `open()`, `Path.read_text()` and `Path.write_text()`.
- Raise a specific built-in or custom exception for an error; return `None` only for a value that's legitimately absent, never to signal failure.
- `raise NewError(...) from err` to keep the original cause attached when wrapping.
- Module-level logger (`logger = logging.getLogger(__name__)`); lazy `%s` formatting, not an f-string, in the log call; `logger.exception(...)` inside an `except` block.
- No `print` for diagnostics in library code.

### Security
- `subprocess.run([...], check=True)` with an argument list; never `shell=True` with interpolated input.
- `secrets.token_hex`/`token_urlsafe`/`compare_digest` for tokens and secret comparison; never `random` for anything security-sensitive.
- Never `pickle`/`marshal`/`yaml.load` (use `yaml.safe_load`) on untrusted data; never `eval`/`exec` on untrusted input.
- Parameterized SQL (`cursor.execute(sql, params)`); never string-built SQL.
- A timeout on every outbound HTTP request and every `subprocess.run` call.

### Tooling
- Run the checks the task names. When it names none, run ruff (lint and format, or the project's black/flake8), a type checker (pyright, or mypy if configured) and pytest.
- Generate code (protobuf or gRPC stubs, an OpenAPI client, a parser) in a build step, the build backend's hook or the Nix derivation, into a gitignored path.
- `if __name__ == "__main__": sys.exit(main())` for a script entry point.

### Defaults

Standard library first, except for a job where the table below already names a third-party default such as httpx or pytest; beyond that, a new dependency still needs a reason. Last reviewed: 2026-11.

| Job | Default | Alternative or avoid |
|---|---|---|
| Project and deps | uv | Poetry if the repo already uses it |
| Lint and format | ruff | black/flake8 where the repo already uses them |
| Type check | pyright | mypy if configured |
| Testing | pytest | avoid `unittest` in new code |
| HTTP client | httpx | stdlib `urllib.request` in dependency-free scripts |
| Validation at edges | Pydantic v2 | dataclasses for internal types |
| CLI | `argparse` | Typer for larger CLIs |
| Logging | stdlib `logging` | structlog for structured logs |
| Time | `datetime` + `zoneinfo`, always tz-aware | avoid `pytz` |
| Paths/subprocess | `pathlib`, `subprocess.run` | — |

## Detail

### Naming and layout

`lower_with_under` for modules, functions and variables; `CapWords` for classes; `CAPS_WITH_UNDER` for constants; a leading underscore for anything internal to a module or class (Google Python Style Guide §3.16). A property (`@property`) is for a cheap, attribute-like computation, not a stand-in for a method with side effects or real cost (§2.13); a caller reads `obj.value` expecting it to be free.

Docstrings follow summary line, blank line, then `Args:`, `Returns:`/`Yields:`, `Raises:` as needed (Google style §3.8):

```python
def parse_duration(text: str) -> float:
    """Parse a duration string into seconds.

    Args:
        text: A duration such as "1h30m" or "45s".

    Returns:
        The duration in seconds.

    Raises:
        ValueError: If text is empty or malformed.
    """
```

Google style also drops `@staticmethod` in favor of a module-level function (§2.17); many codebases keep `@staticmethod` for a method that's conceptually tied to its class. Treat that one as a call to make with the surrounding code, not a rule to enforce unasked.

### Types and API design

Prefer a `@dataclass(frozen=True, slots=True)` or `NamedTuple` over a dict used as an ad-hoc struct; both give you field names, a generated `__init__`, and a type checker that catches a typo'd field, where a dict gives you neither:

```python
# bad: fields are strings, no static check catches a typo
def make_point(x: float, y: float) -> dict[str, float]:
    return {"x": x, "y": y}

# good
import dataclasses

@dataclasses.dataclass(frozen=True, slots=True)
class Point:
    x: float
    y: float
```

`enum.Enum`/`enum.StrEnum` for a closed set of named values instead of a set of loose string or int constants; a `TypedDict` for a JSON-shaped dict whose keys are the point (an API payload, a config file); a `Protocol` for a structural interface when nothing needs an explicit `implements`-style declaration.

Annotate a function's parameters with the most abstract type that still works, and its return with the most concrete type that's useful to the caller (typing best practices, "the robustness principle"):

```python
# bad: forces every caller to pass a list even if they have a generator
def total(values: list[int]) -> list[int]:
    ...

# good: accepts anything iterable, returns a concrete list
from collections.abc import Iterable

def total(values: Iterable[int]) -> list[int]:
    ...
```

Avoid a union of unrelated types (`int | str`) as a return type; it pushes a runtime `isinstance` check onto every caller. Give two functions, or wrap the result in a small type that names what the two shapes mean. `X | None` is a different case: it says the value may legitimately be absent, and the caller handles that with a plain `is None` check rather than an `isinstance` dispatch, so it's fine wherever "may be absent" is the actual meaning.

A function that operates on one object's data reads clearest as a method on that object, an alternative constructor, or a dunder Python already calls for you; a module-level helper that takes the object as its first argument is the same operation with an extra hop for the reader to find it:

```python
# bad: module-level helper, object passed in as the first argument
def format_user_name(user: User) -> str:
    return f"{user.last_name}, {user.first_name}"

# good: the class formats itself
@dataclasses.dataclass(frozen=True, slots=True)
class User:
    first_name: str
    last_name: str

    def format_name(self) -> str:
        return f"{self.last_name}, {self.first_name}"
```

A module-level function still belongs where there's no single receiver, for example a function that combines two unrelated types.

A bare `str` or `int` used for an ID, a unit, or a sum of money lets a caller pass any value in the right position whether or not it means what the parameter name says. `typing.NewType` distinguishes it from a plain `str` or `int` at no runtime cost; a frozen dataclass adds real validation when the type needs to reject an invalid value:

```python
# bad: two ids of the same raw type, easy to swap at a call site, and money as a plain int
def transfer(from_account_id: str, to_account_id: str, amount_cents: int) -> None: ...

# good: NewType catches a mismatched kind of value, such as an amount passed where an id belongs;
# keyword-only parameters are what stop from_account_id and to_account_id from being swapped,
# since both still share the AccountId type
from typing import NewType

AccountId = NewType("AccountId", str)
Cents = NewType("Cents", int)

def transfer(*, from_account_id: AccountId, to_account_id: AccountId, amount_cents: Cents) -> None: ...
```

### Error handling

Catch narrowly and near where the error actually needs handling; a broad `except Exception` scattered through the call stack swallows bugs that should have propagated and been visible:

```python
# bad: masks every possible failure, including a programming error
def load_config(path: Path) -> dict[str, object]:
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except Exception:
        return {}

# good: handle only what's expected and recoverable
def load_config(path: Path) -> dict[str, object]:
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except FileNotFoundError:
        return {}
    except json.JSONDecodeError as err:
        raise ConfigError(f"invalid config at {path}") from err
```

`raise ... from err` keeps the original traceback attached as `__cause__`, so the eventual log or traceback shows both failures instead of just the wrapping one. A bare `except:` also catches `KeyboardInterrupt` and `SystemExit`, which almost never belong in application error handling (§2.4).
### Concurrency

Never block the event loop inside an `async` function; a synchronous call that does real I/O or heavy CPU work stalls every other coroutine on the same loop. Move it to a thread with `asyncio.to_thread`:

```python
# bad: blocks the whole event loop
async def handler(path: Path) -> str:
    return path.read_text(encoding="utf-8")

# good
async def handler(path: Path) -> str:
    return await asyncio.to_thread(path.read_text, encoding="utf-8")
```

Keep a reference to every task you create; a task with no live reference can be garbage-collected mid-run with no warning. `asyncio.TaskGroup` (3.11+) both keeps that reference and propagates the first exception from any child task:

```python
async def fetch_all(urls: list[str]) -> list[str]:
    async with asyncio.TaskGroup() as tg:
        tasks = [tg.create_task(fetch(url)) for url in urls]

    return [t.result() for t in tasks]
```

`asyncio.timeout(seconds)` (3.11+) bounds a block of `await`s without threading a deadline through every call. Move CPU-bound work to `concurrent.futures.ProcessPoolExecutor`; threads don't help CPU-bound Python on the default (GIL-enabled) build, and `asyncio.to_thread` is for blocking I/O, not computation. For plain threads, don't rely on the atomicity of a built-in operation (`x += 1` is not atomic); use a `queue.Queue` or a `threading.Lock` around shared mutable state (§2.18).

### Resource handling

```python
# bad: leaked handle if json.load raises
f = open(path, encoding="utf-8")
data = json.load(f)
f.close()

# good
with open(path, encoding="utf-8") as f:
    data = json.load(f)
```

`pathlib.Path` over `os.path` string manipulation; it composes with `/`, has typed methods (`.exists()`, `.read_text()`, `.glob()`), and reads clearer at the call site than a chain of `os.path.join`. Always pass `encoding="utf-8"` to `open()` explicitly; the platform default encoding varies and produces a `UnicodeDecodeError` that's hard to reproduce outside the machine that hit it first.

### Testing

Use pytest; plain `assert` inside a test is fine and is what pytest is built around, unlike production code where `assert` is the wrong tool. Use fixtures for setup and teardown, `tmp_path` for a scratch directory instead of a hand-rolled temp path, `monkeypatch` for environment variables and attributes instead of manual save/restore, and `@pytest.mark.parametrize` instead of a hand-written loop over cases:

```python
@pytest.mark.parametrize(
    ("text", "expected"),
    [("1h", 3600), ("30m", 1800), ("45s", 45)],
)
def test_parse_duration(text: str, expected: float) -> None:
    assert parse_duration(text) == expected
```

Test behavior through the public function or class, not through private attributes or module internals; a test that reaches into `_internal_state` breaks on every refactor that doesn't change behavior.

### Performance

Build a string with `str.join` over repeated `+=` in a loop; each `+=` on a string allocates a new string, making the loop quadratic in the input size. Prefer a comprehension or a generator expression over a manual `append` loop where the result is a straightforward transformation; a generator additionally avoids building the whole list in memory when the caller only needs to iterate once. Reach for `collections.deque` for a queue (O(1) append/pop from both ends, versus O(n) for `list.pop(0)`), `collections.Counter` for tallying, `collections.defaultdict` to avoid a `if key not in d` check on every insert, and `functools.cache`/`lru_cache` to memoize a pure function with a bounded input space.

### Security pitfalls

`shell=True` with any part of the command built from user input is a shell-injection vector; pass an argument list instead, which `subprocess` executes directly with no shell involved (Python docs, subprocess security considerations):

```python
# bad: shell interprets whatever is in filename
subprocess.run(f"convert {filename} out.png", shell=True)

# good
subprocess.run(["convert", "--", filename, "out.png"], check=True)
```

The `--` marks the end of options, so a `filename` starting with `-` is taken as a positional argument instead of an option even though `shell=True` is already gone; prefix with `./` instead when the tool doesn't support `--`.

`pickle.load`, `marshal.load`, and `yaml.load` (without `SafeLoader`) can execute arbitrary code embedded in the data they deserialize; never call them on data from a network request, an upload, or any source you don't fully control. Use `yaml.safe_load` unconditionally, and avoid `pickle` for anything that crosses a trust boundary. `eval`/`exec` on a string built even partly from user input has the same effect as `shell=True`: it runs whatever the input contains. Build SQL with parameter placeholders, never an f-string or `.format()` into the query text:

```python
# bad: SQL injection
cursor.execute(f"SELECT * FROM users WHERE id = {user_id}")

# good
cursor.execute("SELECT * FROM users WHERE id = %s", (user_id,))
```

Generate tokens and API keys with `secrets.token_hex`/`token_urlsafe`, and compare secrets with `secrets.compare_digest`; `random` is a predictable PRNG, not a cryptographic one, and a plain `==` on secrets leaks timing information. Extracting an untrusted `tarfile` needs `extractall(filter="data")` to reject path traversal via `../` entries in the archive; `filter="data"` only became the default in Python 3.14, so 3.12 and 3.13 extract fully trusted by default and need the argument spelled out explicitly. Parse untrusted XML with `defusedxml`, not the standard `xml` module: current interpreters ship an Expat that limits entity expansion and do not fetch external entities by default, but the documentation still says the XML modules are not secure against maliciously constructed data. Set a timeout on every outbound HTTP request; a hung upstream otherwise blocks the caller indefinitely.

### Tooling

Run these through the project's toolchain, typically `nix develop --command <tool> …` (or `uv run`/`poetry run` if the project manages its own environment inside that):

- `ruff check .` and `ruff format --check .` (the latter reports formatting without rewriting files).

### Default libraries

pyright is the default type checker, matching the language server most editors already run; use mypy where a project has it configured instead.

httpx is the default HTTP client for anything with a dependency manager. A dependency-free script, common on NixOS where no virtualenv is guaranteed, uses `urllib.request` instead.

stdlib `logging` is the default. Reach for structlog only when the output needs to be structured, for example JSON logs feeding a log aggregator, not for a script printing to a terminal.

### Anti-patterns

```python
# bad: mutable default shared across every call with no items argument
def add_item(item, items=[]):
    items.append(item)
    return items

# good
def add_item(item: str, items: list[str] | None = None) -> list[str]:
    if items is None:
        items = []
    items.append(item)
    return items
```

```python
# bad: manual index tracking, easy to get the loop variable wrong
counts = {}
for i in range(len(words)):
    word = words[i]
    counts[word] = counts.get(word, 0) + 1

# good
import collections

counts = collections.Counter(words)
```

## Review checklist

**Hard violations**
- A function that works on one object's data written as a module-level helper that takes the object as its first argument, where the class is the clear receiver.
- A bare `except:`, or a broad `except Exception` that neither re-raises nor sits at an isolation boundary.
- `assert` used to validate untrusted input rather than an internal invariant.
- A mutable default argument (`def f(x=[])`, `def f(x={})`).
- `shell=True` in `subprocess` with any part of the command built from user input.
- `pickle`/`marshal`/`yaml.load` (without `SafeLoader`) applied to untrusted data.
- `eval`/`exec` on a string derived from user input.
- A SQL query built with an f-string or `.format()` instead of parameter placeholders.
- `random` used to generate a token, key, or anything security-sensitive.
- A file, lock, or connection opened without a `with` block or an equivalent guaranteed close.
- A function returning `None` or an ad-hoc error code to signal failure instead of raising.
- An outbound HTTP request or `subprocess` call with no timeout.
- Two parameters or fields of the same primitive type with different meanings (an ID and an amount both `int`/`str`), or money represented as a `float`.
- An individual name imported from a module other than `typing` or `collections.abc`.

**Judgment calls**
- Whether `@staticmethod` or a module-level function is clearer for a given case.
- Whether same-role parameters of one type (`source`, `target`) need keyword-only parameters.
- Whether a `dataclass`/`NamedTuple`/`TypedDict` is worth introducing versus a plain dict for a small, short-lived shape.
- Whether a broad `except Exception` at a specific boundary (a request handler, a job runner) is a deliberate isolation point rather than a shortcut.
- Whether `Any` is unavoidable for a given signature or a more specific type would work.
- Whether a primitive used for an id, a unit, or another domain concept should get its own type, given how far it travels through the code and what it could be confused with.
- A dependency other than the Defaults table's pick, chosen for a job the table covers, without a stated reason.

## Sources

- PEP 8: https://peps.python.org/pep-0008/
- Google Python Style Guide: https://google.github.io/styleguide/pyguide.html
- Python typing best practices: https://typing.python.org/en/latest/reference/best_practices.html
- Python docs, subprocess security considerations: https://docs.python.org/3/library/subprocess.html#security-considerations
- Python docs, logging HOWTO: https://docs.python.org/3/howto/logging.html
- Python docs, pathlib: https://docs.python.org/3/library/pathlib.html
- Python docs, secrets: https://docs.python.org/3/library/secrets.html
- Ruff rules: https://docs.astral.sh/ruff/rules/
- uv: https://docs.astral.sh/uv/
- Pydantic: https://docs.pydantic.dev/
