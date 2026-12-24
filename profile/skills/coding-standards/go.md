# Go

Target current stable Go releases; use 1.22+ features (per-iteration loop variables, range over int) and 1.23+ features (range over iterator functions) when the module's `go.mod` declares a compatible `go` directive, and 1.21+ additions (`slices`, `maps`, `cmp`, `log/slog`) under the same condition. The repository's own `.golangci.yml` and existing package conventions win over anything here; match nearby code first, and let `go.mod` decide which language and standard-library features are actually available.

## Rules

**Errors**
- Never discard an error with `_` for convenience; handle it, return it, or panic only for a truly unrecoverable condition. When ignoring it is deliberate, such as a deferred `Close` on a file opened read-only, say why in a short comment.
- Write error strings lowercase with no trailing punctuation.
- Wrap with `%w` when a caller should inspect the cause via `errors.Is`/`errors.As`; use `%v` at a boundary where the internal error type should not leak.
- Put `%w` at the end of the format string, conventionally `"doing x: %w"`.
- Use sentinel errors (`var ErrNotFound = errors.New(...)`) or typed errors for conditions callers branch on; never match on an error's string.
- Do not both log an error and return it up the stack; the caller (or a single top-level handler) decides how to surface it.
- Add context the caller does not already have; do not repeat what's already in the returned error.

**Control flow**
- One blank line before an `if`, `for`, `switch`, or `select`, or before the comment attached to it, unless the statement opens its block or continues the line above (`else`, a `case` clause, an assignment, an open bracket). A block's closing `}` is followed directly by the next plain statement, except the function's final `return`.
- One blank line after a run of `:=` or `var` declarations, unless the block ends there. An `if` that checks the error or value assigned on the line directly above stays attached to it. One blank line before the function's final `return`, even after a closing `}`, unless it is the only statement in the body.
- Return early on an error or any other guard condition; keep the happy path at the lowest indentation level.
- Never write an `else` after a block that ends in `return`.
- Never leak a goroutine: know when each one exits (document it where that is not obvious), and avoid a goroutine blocked forever on a channel send or receive with no reader.

**Imports**
- Group imports as standard library, then external packages, then the module's own packages, separated by blank lines; run `goimports -local <module-path>` to get the last split.

**Naming**
- Use `MixedCaps`, not underscores.
- Do not repeat the package name, receiver name or type name inside an identifier (`chubby.File`, not `chubby.ChubbyFile`).
- Name getters as nouns, not `GetX` (`Count`, not `GetCount`); name actions as verbs.
- Keep initialisms consistently cased: `URL`, `ID`, `ServeHTTP`, not `Url`, `Id`.
- Give package names short, lowercase, meaningful names; never `util`, `common`, `helpers` or `api`.
- Keep variable names short in small scopes and more descriptive the farther they live from their declaration.
- Write doc comments as full sentences starting with the name being documented.

**Concurrency and context**
- Take `ctx context.Context` as the first parameter; never store a `Context` inside a struct.
- Never define a custom `Context` type.
- Prefer synchronous functions; let the caller add concurrency if it needs to.
- Never copy a `sync.Mutex` (including via passing a struct that embeds one by value).
- The sender closes a channel, never the receiver.

**API shape**
- Define interfaces in the consumer package, not the producer; return concrete types from constructors.
- Do not pre-define an interface "for future mocking" before a second implementation exists.
- Keep interfaces small; prefer one or two methods.
- Put operations on a type's data as methods on that type; implement `fmt.Stringer`, `encoding.TextMarshaler`/`TextUnmarshaler`, or the `sort`/`cmp` interfaces via methods where relevant. Package-level functions stay fine for constructors (`NewX`, `ParseX` returning the type) and for anything with no clear receiver; Go does not want everything turned into a method.
- Give an ID, a unit or a money amount its own named type (`type UserID string`, `type Cents int64`) instead of passing the bare primitive around, at least where it crosses a function boundary or could be confused with another same-typed parameter; add a validating constructor only when the type has an invariant to check. Money is never a `float32` or `float64`: integer minor units (`type Cents int64`) or a decimal type. Never give two parameters of the same primitive type different meanings, such as an account ID and an amount both typed as `string`; a named type per meaning stops them from being swapped. When two parameters share the same type but play different roles instead, such as a transfer's `from` and `to`, only a struct or parameter object with named fields — not the named type alone — stops them from being passed in the wrong order.
- Pass values, not pointers, unless the function needs to mutate the argument or the value is large; never `*string` or `*io.Reader` to avoid a copy. A pointer is fine for an optional field, such as JSON or protobuf, where nil means absent.
- Choose a pointer receiver when the method mutates the receiver, the receiver contains a `sync.Mutex`, or the receiver is large; do not mix pointer and value receivers on the same type.
- Prefer `var t []string` (nil slice) over `[]string{}`, except where JSON output must be `[]` rather than `null`.

**Security**
- Pass SQL values as query arguments (`db.QueryContext(ctx, query, args...)`); never build a query with `fmt.Sprintf` or concatenation.
- Run a subprocess with `exec.CommandContext(ctx, name, args...)`, with `--` before a user-supplied argument; never through `sh -c` with interpolated input.
- Never use `math/rand` for anything security-sensitive; use `crypto/rand`.
- Set `ReadHeaderTimeout` on every `http.Server`; the zero value lets a slow client hold a connection open forever.

**Tooling**
- Run the checks the task names. When it names none, run `gofmt`/`goimports`, `go vet`, `staticcheck` where the project has it configured, `govulncheck` and `go test -race ./...`.
- Generated code is checked in, since `go build` runs no generators: declare each generator in a `//go:generate` directive, pin it (a `tool` directive in `go.mod`, or the dev shell), keep the `// Code generated … DO NOT EDIT.` header, and regenerate instead of hand-editing the output.

### Defaults

Standard library first; the table below names the exceptions worth reaching for. A new dependency still needs a reason. Last reviewed: 2026-11.

| Job | Default | Alternative or avoid |
|---|---|---|
| HTTP routing | `net/http` `ServeMux` (1.22+) | a router library when ServeMux lacks a needed feature |
| Logging | `log/slog` | avoid logrus in new code |
| CLI | `flag` | `cobra` when the CLI has multiple subcommands |
| Postgres | `pgx` + `sqlc` | avoid `lib/pq` and ORMs |
| Testing | `testing` + `testify` | `go-cmp` when comparing structs directly |
| Concurrency | `errgroup` | — |
| Collections | `slices`, `maps`, `cmp` | avoid `golang.org/x/exp` equivalents |
| Config | `encoding/json` / env vars | — |

## Detail

### Naming and layout

Package names are a naming decision, not a home for stray types. A package called `util` or `common` becomes a dumping ground with no cohesion; name it for what it provides (`ratelimit`, `retry`, `token`). Organize files within a package by cohesion, not by rigidly enforcing one type per file: a small file per type fragments related logic that a reader would want to see together.

Doc comments are full sentences starting with the name they document, because `go doc` and godoc render them verbatim:

```go
// Parse parses s as a duration string such as "1h30m".
// It returns an error if s is empty or malformed.
func Parse(s string) (time.Duration, error) { ... }
```

### Types and API design

Interfaces belong in the package that consumes them, not the package that implements them (Go Code Review Comments, "Interfaces"). A producer package returns a concrete type; the consumer declares the interface it needs, sized to exactly the methods it calls. This keeps interfaces small and avoids interfaces defined speculatively "for mocking" before a real second implementation exists.

```go
// bad: producer defines a broad interface nobody but it implements
package store

type Store interface {
    Get(id string) (Item, error)
    Put(item Item) error
    Delete(id string) error
    List() ([]Item, error)
}

// good: producer returns a concrete type
package store

type Store struct{ /* ... */ }
func (s *Store) Get(id string) (Item, error) { ... }

// consumer declares only what it needs
package handler

type itemGetter interface {
    Get(id string) (Item, error)
}
```

Pass values by default; a pointer is for mutation, a large struct, or a type that must not be copied (anything embedding a `sync.Mutex`). Passing `*string` or `*io.Reader` "to save a copy" is nearly always unnecessary since Go already passes the underlying data by reference where it matters (slices, maps, interfaces, strings share their backing storage).

Choose functional or variadic options (`WithTimeout(d)`) when most callers pass zero or one option; choose an explicit options struct when most callers configure several fields, since a struct's field names document themselves at the call site better than a long chain of option functions.

Put a function that reads or changes a type's data on that type, as a method, instead of a package-level function that takes the value as its first argument. A method shows up on the type's own documentation and reads as `order.Total()` instead of `Total(order)`:

```go
// bad: package-level function, doesn't show up under Order in godoc
func Total(o Order) Cents { return o.subtotal - o.discount }

// good: method on Order
func (o Order) Total() Cents { return o.subtotal - o.discount }
```

The same goes for formatting and parsing: implement `fmt.Stringer` instead of a free `OrderToString`, `encoding.TextMarshaler`/`TextUnmarshaler` instead of hand-rolled `MarshalOrder`/`UnmarshalOrder` helpers. A package-level function is still the right shape for a constructor (`NewOrder`, `ParseOrder` that returns an `Order`) or for anything that has no single clear receiver, such as a function combining two unrelated types; Go's own standard library keeps those free, and forcing every function onto a type just to have a receiver is not the goal.

A bare `string` or `int` doesn't say what a value holds, and two parameters of the same primitive type with different meanings compile fine in either order:

```go
// bad: nothing stops from and to from being swapped
func Transfer(from, to string, amount int) error

// good: a mismatched type between the account and the amount is a compile error
type AccountID string
type Cents int64

// from and to still share the AccountID type, so the type alone doesn't stop
// them from being swapped; a struct or parameter object with named fields does
func Transfer(from, to AccountID, amount Cents) error
```

`type Cents int64` for a money amount, or `type UserID string` for an identifier, keeps a raw number from being passed where a different raw number was expected. A named type built on a plain primitive does not validate anything by itself: `Cents(-5)`, an untyped constant, or the zero value all bypass a constructor nobody called. When the type carries an invariant that must hold, wrap it in a struct with an unexported field and a validating constructor instead:

```go
type Percentage struct{ value int }

func NewPercentage(v int) (Percentage, error) {
    if v < 0 || v > 100 {
        return Percentage{}, fmt.Errorf("percentage %d out of range", v)
    }

    return Percentage{value: v}, nil
}
```

`time.Duration` is the standard library's own example of a named type with no such invariant: it is an `int64` of nanoseconds, and the named type with its constants (`time.Second`, `5*time.Minute`) keeps a duration distinct from an unrelated count in typed code, though an untyped constant still compiles (`time.Sleep(5)` sleeps 5 nanoseconds).

### Error handling

Go's error handling treats an error as a normal return value, checked immediately, not an exception unwound through the stack. Return early on error and keep the success path unindented:

```go
// bad
func process(path string) error {
    f, err := os.Open(path)
    if err == nil {
        defer f.Close()
        data, err := io.ReadAll(f)
        if err == nil {
            return handle(data)
        } else {
            return err
        }
    } else {
        return err
    }
}

// good
func process(path string) error {
    f, err := os.Open(path)
    if err != nil {
        return err
    }
    defer f.Close()

    data, err := io.ReadAll(f)
    if err != nil {
        return err
    }

    return handle(data)
}
```

Prefer a sentinel (`var ErrNotFound = errors.New("not found")`) or a typed error over matching on `err.Error()`, which breaks the moment the message wording changes. `errors.Join` (1.20+) combines multiple errors from, for example, a batch operation, without losing any of them.

Never discard an error with `_` unless the call cannot fail in a way the program cares about (and even then, prefer to check it). Never both log an error and return it: that produces one failure logged twice by two different functions, obscuring which one actually handled it.

### Concurrency and async

Go has no separate async model; the same functions run either directly or inside a goroutine. Keep library functions synchronous and let the caller decide whether to run them concurrently with `go f()`; a function that spawns unmanaged goroutines internally takes away that choice and makes lifetimes hard to reason about.

Always know when a goroutine exits. A goroutine blocked forever on an unbuffered channel send with no reader, or waiting on a `WaitGroup` that never reaches zero, is a leak; document the exit condition in the function's doc comment when it isn't obvious from the signature.

```go
// bad: goroutine has no way to stop
go func() {
    for {
        result := <-work
        process(result)
    }
}()

// good: goroutine stops when ctx is done
go func() {
    for {
        select {
        case <-ctx.Done():
            return
        case result := <-work:
            process(result)
        }
    }
}()
```

The channel's sender closes it, never the receiver; closing a channel you only read from panics the next writer. Use `sync.WaitGroup` or `golang.org/x/sync/errgroup` to wait for a known set of goroutines and collect the first error. Never copy a `sync.Mutex` (or any struct embedding one); copying it duplicates the lock state and breaks mutual exclusion silently, with no compiler error. Always run `go test -race ./...`; the race detector catches data races that pass every functional test.

### Resource handling

Call `defer resource.Close()` immediately after a successful acquisition, not at the end of the function body, so the release is never separated from the acquisition by code that could return early and skip it:

```go
f, err := os.Open(path)
if err != nil {
    return err
}
defer f.Close()
```

Check the error from `Close()` on a writer when a failed flush would silently lose data; a deferred `f.Close()` that discards its error is fine for a read-only file but not for a file you wrote to and need durably on disk.

For HTTP servers, set `ReadHeaderTimeout` (and typically `ReadTimeout`, `WriteTimeout`, `IdleTimeout`) on `http.Server`; an unbounded server without them is vulnerable to slow-client resource exhaustion. Wrap request bodies with `http.MaxBytesReader` when accepting client input. For HTTP clients, always set a timeout on `http.Client`; the zero-value client has none and can hang indefinitely. Always close response bodies, even when discarding the response.

### Testing

Write table-driven tests with named fields, so a failure message references the case by name, not by index:

```go
tests := []struct {
    name    string
    input   string
    want    int
    wantErr bool
}{
    {name: "empty", input: "", want: 0, wantErr: true},
    {name: "single digit", input: "5", want: 5},
}
for _, tt := range tests {
    t.Run(tt.name, func(t *testing.T) {
        got, err := Parse(tt.input)
        if tt.wantErr {
            require.Error(t, err)
            return
        }
        require.NoError(t, err)
        assert.Equal(t, tt.want, got)
    })
}
```

Use `t.Helper()` in test helper functions so failures report the caller's line, not the helper's. Inside a subtest (`t.Run`), `t.Fatal` ends only that case, so the remaining cases still run; in a plain loop without `t.Run`, use `t.Error` plus `continue` so one failing case doesn't hide the rest, and reserve `t.Fatal` for a setup failure the test cannot proceed past. Never call `t.Fatal` from any goroutine other than the one running the test; the test binary does not know how to unwind another goroutine. Report failures as `got X, want Y`. Default to testify, a deliberate choice over the Go wiki's "Test Comments" advice against assertion libraries: `require` for a setup step or precondition that should stop the test outright, `assert` everywhere else, so one test run can report every failing case instead of just the first. Use `go-cmp` (`cmp.Diff`) for struct comparisons and diffs, including inside a testify assertion, rather than a manual field-by-field check.

### Performance

Prefer `strings.Builder` over repeated string concatenation in a loop; each `+=` on a string allocates a new backing array. Preallocate slices with `make([]T, 0, n)` when the final size is known or estimable, to avoid repeated reallocation as the slice grows.

Use `sync.Pool` only after profiling shows allocation is a real bottleneck; it adds complexity that isn't worth it for cold paths. Prefer buffered channels sized to the expected burst when a producer and consumer run at different rates, to reduce the number of context switches.

### Security pitfalls

Use parameterized queries for every SQL statement that includes user input; string-formatting a value into a query is a SQL-injection vector regardless of how the value is validated elsewhere. Build `os/exec` commands from argument slices, with a literal `--` before a user-supplied argument that could otherwise be parsed as a flag (`exec.Command("git", "clone", "--", url)`; without it, a `url` of `--upload-pack=/bin/sh` runs an arbitrary command instead of naming a repository). Never shell out through `sh -c` with interpolated user input. Use `html/template`, not `text/template`, to render anything that ends up in an HTML response; `text/template` performs no contextual escaping and is an XSS vector.

### Dependencies

Keep `go.mod` minimal; run `go mod tidy` after adding or removing an import so the module file matches actual usage. Run `govulncheck` to catch known vulnerabilities in the dependency graph, and re-run it after updating dependencies, not just once at release time.

### Tooling

Run these through the project's toolchain, typically `nix develop --command <tool> …`:

The module-wide forms are `gofmt -l .`, `go vet ./...`, `staticcheck ./...`, `govulncheck ./...` and `go test -race ./...`.

### Default libraries

`ServeMux` gained method matching and wildcard path patterns in Go 1.22, which covers most routing needs from the standard library alone; reach for a router library only for a feature ServeMux still lacks, such as named route groups or middleware chaining.

`pgx` is the actively maintained low-level Postgres driver, and `sqlc` generates typed query functions from SQL you write yourself; together they avoid both `lib/pq` (in maintenance mode) and the indirection of an ORM.

`errgroup` waits for a group of goroutines and returns the first error among them, which a plain `sync.WaitGroup` doesn't give you.

### Anti-patterns

```go
// bad: logging and returning the same error
if err != nil {
    log.Printf("failed to save user: %v", err)
    return err
}

// good: add context and let the caller decide how to surface it
if err != nil {
    return fmt.Errorf("saving user %s: %w", id, err)
}
```

## Review checklist

**Hard violations**
- An error discarded with `_` instead of handled, returned, or deliberately (and visibly) ignored with a comment saying why.
- An error both logged and returned by the same function.
- An `else` following a block that ends in `return`.
- A `Context` stored in a struct field, or a custom `Context` type.
- A copied `sync.Mutex` (directly, or via a struct embedding one passed by value).
- A channel closed by a receiver instead of the sender.
- `math/rand` used to generate a key, token or session identifier.
- A raw SQL query built with string formatting instead of parameters.
- `os/exec` invoked via a shell string with unsanitized user input.
- An `http.Server` with no `ReadHeaderTimeout` (or equivalent timeouts) handling external traffic.
- A goroutine with no documented or evident exit condition.
- A function that works on one type's data written as a package-level helper instead of a method or standard interface implementation, where the type is the clear receiver; constructors and functions with no clear receiver stay package-level.
- Two parameters or fields of the same primitive type with different meanings (an ID and an amount both `string`).
- Money represented as `float32` or `float64` instead of an integer-based named type.

**Judgment calls**
- Whether an interface belongs in the consumer package or is shared infrastructure.
- Whether a bare primitive standing in for an ID, a unit or another domain concept deserves its own named type.
- Whether same-role parameters of one type (`from`, `to`) need a struct or parameter object with named fields.
- Whether a pointer receiver is justified by mutation or size, or is just habit.
- Whether error wrapping should use `%w` (caller may inspect) or `%v` (hide internals at a boundary).
- Whether a functional-options API or a plain struct fits the number of callers and their needs better.
- Whether a package name is cohesive or a `util`-style catch-all in disguise.
- Whether a goroutine's lifetime is documented clearly enough for a caller to reason about leaks.
- A dependency other than the Defaults table's pick for a job the table covers, without a stated reason.

## Sources

- Go Code Review Comments: https://go.dev/wiki/CodeReviewComments
- Google Go Style Guide, best practices: https://google.github.io/styleguide/go/best-practices
- Effective Go: https://go.dev/doc/effective_go
- Go blog, working with errors (1.13): https://go.dev/blog/go1.13-errors
- Three Dots Labs, recommended Go libraries: https://threedots.tech/post/list-of-recommended-libraries/
- Go 1.22 release notes: https://go.dev/doc/go1.22
