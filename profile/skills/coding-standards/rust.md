# Rust

Target the 2024 edition on Rust 1.85 or newer. The repository's own `rustfmt.toml`, `clippy.toml` and `Cargo.toml` lint tables win over anything here; match the conventions of the surrounding code before reaching for a rule from this file. `Cargo.toml`'s `edition` and `rust-version` fields decide which language features are available, and the crate's existing dependency choices (`thiserror` vs `anyhow`, `tokio` vs `async-std`) decide which idiom to follow in new code.

The Google Rust style guide is adopted for its general rules. The API design rules in "Types and API design" (Detail) bind library code; in application code they are strong defaults, and simplicity wins where they conflict, so a private type used in one place needs no builder or newtype.

## Rules

**Naming and shape**
- Never prefix a getter with `get_`; write `fn name(&self)`, not `fn get_name(&self)` (C-GETTER).
- Name conversions by cost: `as_` for cheap borrowed views, `to_` for expensive or owned conversions, `into_` for consuming conversions (C-CONV).
- Name iterator methods `iter`, `iter_mut`, `into_iter` (C-ITER).
- Return owned data from functions instead of writing through out-parameters; return a tuple or a struct (C-NO-OUT).
- Take `&str`, `&[T]` and `&Path` in signatures, not `&String`, `&Vec<T>` or `&PathBuf`; take `&T`, not `&Box<T>`, and `Option<&T>`, not `&Option<T>`.
- Keep struct fields private and expose behavior through methods (C-STRUCT-PRIVATE); an options struct passed to a constructor may keep all fields public.
- Give every public type `new()` as its static inherent constructor where one makes sense (C-CTOR).
- Put a function that works on one type's data in that type's `impl` block as a method, not as a free function taking the value as its first argument (C-METHOD); implement `From`, `TryFrom`, `FromStr`, `Display`, `Default`, `Iterator`/`IntoIterator` or `AsRef` instead of a free `parse_x`/`x_to_string` helper. A free function is fine with no clear receiver: it combines several unrelated types, or it's a constructor-like entry point idiomatic Rust keeps free.
- Wrap a domain value (an ID, a unit, a money amount, a duration stored as a number, a validated string) in a newtype instead of a bare `String`, `u32` or `bool` when it crosses a function boundary or could be confused with another same-typed parameter; keep the field private, and add a validating constructor only when the type has an invariant to check (C-NEWTYPE, C-CUSTOM-TYPE, C-NEWTYPE-HIDE). Money is never an `f32` or `f64`: integer minor units or a decimal type. Never give two parameters or fields of the same primitive type different meanings, such as an account ID and a money amount both typed as `u32`; a newtype per meaning makes them impossible to swap. When two parameters share the same type but play different roles instead, such as a transfer's `from` and `to` account IDs, a shared newtype does not stop them from being passed in the wrong order; a struct or parameter object with named fields does.
- Reach for a builder when a constructor would need more than three or four optional parameters (C-BUILDER).

**Documentation**
- Give every public item a doc comment; start the crate root with a `//!` overview (C-CRATE-DOC).
- Document `# Errors`, `# Panics` and `# Safety` on any public function that can fail, panic or requires an invariant from the caller (C-FAILURE).
- Write doctests that compile and use `?`, not `.unwrap()` (C-QUESTION-MARK, C-EXAMPLE).

**Errors**
- Define typed error enums for libraries, commonly with `thiserror`; use `anyhow` or `eyre` with `.context()` in applications.
- Implement `std::error::Error + Send + Sync + 'static` on public error types, with a lowercase `Display` message and no trailing punctuation (C-GOOD-ERR).
- Propagate errors with `?` and rely on `From` conversions instead of hand-written match-and-return boilerplate.
- Use `Option` when a value may be absent, such as a lookup miss or an optional field, never to signal an error; every failure, even one without extra detail, returns a `Result` with an error type. Use `panic!` only for bugs and broken invariants.
- Outside tests and examples, never call a bare `.unwrap()`; call `.expect()` only on a proven invariant and name that invariant in the message.
- Do not use `panic::catch_unwind` except at an FFI or thread-pool boundary.
- Never read through a poisoned `std` mutex with `PoisonError::into_inner`; let `.lock().expect(..)` panic.
- Never discard a `Result` with `let _ =` for convenience; handle it or propagate it. When ignoring it is deliberate, such as a send on a channel whose receiver may already be gone, write `let _ =` with a short comment stating why.

**Unsafe**
- Write a `// SAFETY:` comment above every `unsafe` block stating the invariant that makes it sound.
- Keep `unsafe` minimal and wrap it behind a safe public API.
- Put unsafe operations inside `unsafe fn` bodies in their own `unsafe {}` block; the 2024 edition warns otherwise.

**Async and concurrency**
- Never block a thread inside an async function; move blocking work to `spawn_blocking` or a dedicated thread.
- Never hold a `std::sync::Mutex` guard across an `.await` point.
- Keep channels bounded unless the workload needs an unbounded one.
- Check that every branch of a `select!` is safe to cancel before relying on it.

**Crates and workspace**
- Start a new Rust project as a Cargo workspace, even with one crate: a root manifest with `[workspace]` (with `resolver` set, since a virtual workspace has no edition to infer it from), `[workspace.package]`, `[workspace.dependencies]` and `[workspace.lints]`. Members inherit with `<field>.workspace = true`, `<dep>.workspace = true` and `[lints] workspace = true`.
- Decide the crate layout before writing code. A plan or design for Rust work names each crate, whether it is a library or a binary, and the workspace crates it depends on.
- One crate per binary. Small binaries that belong to it may be `src/bin/` targets; they share the package's dependencies. `main.rs` holds argument parsing, wiring and exit codes; logic lives in modules of the crate.
- A module is the default unit. A new crate needs one of these reasons, named in the plan or design: a second consumer; a dependency weight (async runtime, TLS, proc-macro, a UI library) that other consumers should not carry; a security boundary between code that handles untrusted input and privileged code; a domain core that is tested without I/O.
- A shared crate holds one concern. Split it when a consumer uses only part of it and pays for a dependency of the rest; a cargo feature does not help there, since a workspace build unifies features.
- Put test helpers shared between crates in a library crate used only through `[dev-dependencies]`.

**Dependencies and lints**
- Disable default features the crate does not need, typically with `default-features = false` plus the specific features actually used.
- Configure Clippy in `[workspace.lints.clippy]`, or in `[lints.clippy]` for a crate outside a workspace, not with scattered `#![warn]` attributes.
- Commit `Cargo.lock` by default, for libraries as well as binaries.
- Generate code in `build.rs` into `OUT_DIR` and include it with `include!(concat!(env!("OUT_DIR"), "/name.rs"))`, with a `cargo::rerun-if-changed` line per input; never write generated code under `src/`.
- Run the checks the task names. When it names none, run `cargo fmt`, `cargo clippy --all-targets -- -D warnings` and `cargo test`, or `nix flake check` where the flake's checks cover them.

**Style**
- Prefer unique ownership and borrowing over `Rc` and `Arc`. Call `.clone()` only for a real deep copy, never to satisfy the borrow checker; restructure ownership instead. Cloning an `Rc` or `Arc` is fine.
- Prefer `derive` over a hand-written trait impl. Define a trait only for generics, `impl Trait`/`dyn Trait` or an extension trait (`Ext` suffix), never to group code.
- Do not end a `match` on your own enum with a `_` arm that would hide future variants; a foreign `#[non_exhaustive]` enum needs one.
- Annotate the binding instead of using turbofish: `let n: u32 = s.parse()?;`. Always do so for `.into()`, `.parse()` and a `collect()` whose target is not obvious.
- Use `#[rustfmt::skip]` only for deliberate alignment or generated code.
- Use no unstable features and run no code before `main` (`ctor`).
- Use `checked_*`, `saturating_*` or `wrapping_*` explicitly wherever overflow is a real possibility; do not rely on debug-mode panics as a substitute.
- Prefer `impl Trait` or a generic bound over `Box<dyn Trait>` unless you need dynamic dispatch or a heterogeneous collection (C-GENERIC, C-OBJECT).
- Implement `From`/`TryFrom`/`AsRef` for conversions; never implement `Into` directly (C-CONV-TRAITS).

**Control flow**
- One blank line before an `if`, `for`, `while`, `loop`, or `match`, or before the comment attached to it, unless the statement opens its block or continues the line above (`else`, a `match` arm, an assignment, an open bracket, an attribute). A block's closing `}` is followed directly by the next plain statement, except the function's tail expression or final `return`.
- One blank line after a run of `let` bindings, unless the block ends there. One blank line before the function's tail expression or final `return`, even after a closing `}`, unless it is the only statement in the body.
- Prefer `if let` or `let-else` over checking and then unwrapping, and `let-else` with an early `return` over a nested `if let` pyramid; a let-chain (`if let Some(x) = a && let Some(y) = b`) needs the 2024 edition and Rust 1.88 or newer.
- Use an exhaustive `match` instead of an `if`/`else if` ladder over an enum's variants.

**Imports**
- Group imports as standard library, external crates, then the crate's own modules, separated by blank lines. Keep the groups by hand, since rustfmt's `group_imports` is unstable.
- Import no globs, except `use super::*` in an inline test module, `use Enum::*` inside a function focused on that enum, and `pub use sub::*` in a non-leaf module.
- Write one `use` per module. Items of the same module share braces (`use std::{fs, io};`), but a path never nests inside the braces (`use std::{fs::File, io::Read};` is wrong). rustfmt's `imports_granularity = "Module"` enforces this but is nightly-only, so do it by hand.
- Import a trait inside the function that uses it, unless the whole file uses it.
- Call free functions qualified by their module (`mem::swap`, `fs::read`) and use types unqualified (`HashMap`), except for ambiguous names (`io::Error`) or an `as` rename.

### Defaults

Standard library first; the table below names the exceptions worth reaching for. A new dependency still needs a reason. Last reviewed: 2026-11.

| Job | Default | Alternative or avoid |
|---|---|---|
| Build | crane (flake `packages`/`checks`) | avoid a hand-rolled `mkDerivation` running `cargo build`; `rustPlatform.buildRustPackage` only for packaging into nixpkgs itself |
| Linker | `mold` (Linux targets only) | the default linker on non-Linux targets |
| Errors | `thiserror` (libraries), `anyhow` (applications) | `color-eyre` when a CLI app wants richer error reports |
| Logging | `tracing` + `tracing-subscriber` | `log` when the library is small and synchronous |
| CLI | `clap` (derive) | `lexopt` when compile time matters |
| Serialization | `serde` + `serde_json`/`toml` | — |
| HTTP client | `reqwest` | `ureq` when the tool only needs synchronous requests |
| HTTP server | `axum` | — |
| Async runtime | `tokio` | avoid `async-std` (discontinued) |
| Date/time | `jiff` | `time` when jiff doesn't fit; avoid new `chrono` use |
| SQL | SeaORM, with its query builder for hand-written queries | avoid using `sqlx` directly; avoid adding `diesel` (synchronous) |
| Lazy init | `LazyLock`/`OnceLock` | avoid `lazy_static`, `once_cell` |
| Testing | `#[test]`, `insta`, `proptest` | — |
| Parallelism/channels | `rayon`, tokio channels, std `mpsc` | `crossbeam-channel` when you need `select!` |
| Crypto | `rustls`, `argon2`, `sha2`/`blake3` | never hand-rolled crypto |

## Detail

### Naming and layout

Casing follows RFC 430 (C-CASE): types and traits are `UpperCamelCase`, everything else is `snake_case`, constants and statics are `SCREAMING_SNAKE_CASE`. Word order in a name should read as a sentence fragment, so `set_position` reads better than `position_set` (C-WORD-ORDER).

Getters never carry a `get_` prefix (C-GETTER):

```rust
// bad
fn get_name(&self) -> &str { &self.name }

// good
fn name(&self) -> &str { &self.name }
```

Conversion methods signal their cost in the name (C-CONV): `as_str` borrows cheaply, `to_string` allocates, `into_bytes` consumes `self`. Getting this wrong misleads callers about the cost of a call they cannot see the body of.

Constructors and accessors follow fixed names. Use `new` for the plain constructor, `new_with_foo` for a variant, `try_new` when construction can fail and `from_foo` for a conversion, backed by a `From` or `TryFrom` impl. An accessor is `foo` (borrow), `foo_mut` (mutable borrow), `set_foo`, `take_foo` (move out, leaving a default or `None`), `replace_foo` (return the old value) or `with_foo` / `with_mut_foo` (closure accessors, `obj.with_foo(|foo| ..)`, for interior mutability or validation after a change). A type with `len` also has `is_empty`. Give lifetimes descriptive names, especially on types, and use `'_` where it works; a single letter is fine for a plain input-to-output relation or `for<'a>`, with at most two. Keep generic parameters short (`T`, `K`, `V`) and avoid obscure abbreviations.

Name a file after its primary item (`order.rs` for `Order`). Split a file when it groups more than one real concern. A non-leaf module (`mod.rs`, or the `<name>.rs` sibling in the 2018+ layout) holds only `mod` declarations and re-exports, no logic. Keep `pub(crate)` visibility as the default for anything not part of the crate's external API, and reserve `pub` for what other crates actually need.

### Types and API design

A function that reads or transforms a type's data belongs on that type, not in a free function that takes the value as its first argument (C-METHOD). A method shows up on the type's autocomplete and reads as `order.total_with_tax()` at the call site instead of `total_with_tax(&order)`:

```rust
// bad: free function, doesn't show up on Order's autocomplete
fn total_with_tax(order: &Order, rate_bps: u32) -> Cents {
    Cents(order.subtotal().0 * (10_000 + rate_bps) / 10_000)
}

// good: method on Order, rate in basis points so the total stays integer cents throughout
impl Order {
    fn total_with_tax(&self, rate_bps: u32) -> Cents {
        Cents(self.subtotal().0 * (10_000 + rate_bps) / 10_000)
    }
}
```

The same goes for conversions: implement `FromStr` instead of a free `parse_order_id`, `Display` instead of `order_id_to_string`, `From`/`TryFrom` instead of `to_order_id`. Callers already know `.parse()` and `.to_string()`; a one-off free function is a name they have to go find first. A free function still makes sense with no clear receiver: `mem::swap` belongs to neither of the two values it swaps, and a handful of standalone constructors (`iter::once`, `iter::repeat`) stay free because Rust's own API keeps them that way.

Prefer specific types over stringly-typed or boolean-typed APIs. A function that takes two `bool` parameters is unreadable at the call site; an enum documents the choice (C-CUSTOM-TYPE):

```rust
// bad
fn resize(&mut self, width: u32, height: u32, preserve_aspect: bool);

// good
enum AspectRatio { Preserve, Stretch }
fn resize(&mut self, width: u32, height: u32, aspect: AspectRatio);
```

Take ownership only when the function needs to own the value; otherwise take a reference and let the caller decide whether to clone (C-CALLER-CONTROL). A function that takes `String` when it only reads the value forces every caller to allocate.

Implement the common traits that make a type behave predictably in the rest of the ecosystem (C-COMMON-TRAITS). Libraries implement them eagerly, since a downstream crate cannot add them to a foreign type; applications add them on demand. `Debug` goes on every public type (C-DEBUG). Implement `PartialEq` and `PartialOrd` by default, and `Eq` and `Ord` only when needed: map keys need `Hash + Eq`, and a type with a total ordering gets `Ord`. Implement `Clone` for most types, except those that own an external resource; `Copy` only when the type will stay `Copy`; an error type is `Copy` when it can be. Missing `Debug` turns every `dbg!` or test assertion failure involving the type into a dead end. When `Debug`'s derived output would be uninformative for an empty collection or unit-like variant, make sure it still distinguishes the empty case from a populated one (C-DEBUG-NONEMPTY).

Use `Deref` only for smart pointers, never as a shortcut to expose a field's methods on the containing type (C-DEREF); implicit deref coercion that leaks unrelated methods surprises callers and complicates the API surface.

Seal a trait (C-SEALED) when external implementations would break the crate's invariants, and keep newtypes' inner fields private so a future change of representation does not break callers (C-NEWTYPE-HIDE). Don't add trait bounds to a struct definition that a derive would already require (C-STRUCT-BOUNDS); a bound on the struct itself forces every user of the struct to satisfy it even where the bound isn't needed, and duplicates whatever bound the relevant `impl` block already states.

Functions that accept "smart pointer or plain value" should take the value by generic parameter or reference rather than forcing callers to box it first (C-SMART-PTR, C-INTERMEDIATE): a caller with an owned value shouldn't have to allocate just to satisfy the signature. Give a function a single obvious name rather than several overloaded variants distinguished only by argument type (C-OVERLOAD); Rust has no overloading, and a family of `from_str`, `from_bytes`, `from_reader` methods is clearer than trying to fake it with generics that blur the call site's intent. Use a bitflags type (commonly the `bitflags` crate) instead of a loose collection of `bool` or `u32` constants for a set of independent on/off flags (C-BITFLAG).

Validate a value at the point it's constructed, and let the type itself guarantee the invariant afterward (C-VALIDATE): a `NonEmptyVec` or `Percentage(u8)` newtype with a checked constructor keeps every downstream user from re-checking the same invariant.

```rust
// bad: nothing stops out-of-range values after construction
struct Percentage(u8);

// good: the constructor is the only place the invariant is checked
struct Percentage(u8);
impl Percentage {
    pub fn new(value: u8) -> Result<Self, PercentageError> {
        if value > 100 {
            return Err(PercentageError::OutOfRange(value));
        }

        Ok(Self(value))
    }
}
```

Prefer a newtype over a type alias, which creates no distinct type, and a struct with named fields over a tuple, except for newtypes and very local use. Implement the standard trait instead of an inherent lookalike (`FromStr`, not an inherent `from_str`; `Default`, not a `default()` method), and implement `Default` for any type whose `new()` takes no arguments. An options struct has all fields public by design, the exception to private fields, and implements `Default` so callers can write `..Default::default()`.

A library function that only iterates returns `impl Iterator` instead of a `Vec`. A slice is the default parameter type; take `impl IntoIterator` when the function only iterates and callers hold other collection types. Application code almost never needs an `impl Into<T>` parameter; take `T`.

Attributes and macros:

- Put `#[must_use]` on functions whose result matters and on error and lazy types.
- Put `#[non_exhaustive]` on public library types that will grow, and on public structs with public fields used across crates, unless the fields are stable or struct-update syntax is intended.
- Mark a function `const fn` only if it is meant to stay const.
- Never use another crate's `#[doc(hidden)]` items.
- Overload an operator only for a mathematical meaning.
- Reach for a macro last: functions and types first, then `macro_rules!`, then code generation, with `proc_macro` the final option.

When matching a foreign `#[non_exhaustive]` enum, list the variants you handle and cover the rest with `_`, or use `if let`. A `_` is also fine inside a turbofish when one is forced.

The official Rust Style Guide and the API Guidelines apply where this file is silent.

Keep iterator chains short. Do not build one inside a `for` header, and do not use `for_each` without a reason a `for` loop cannot meet. Join more than two strings with `format!` or `write!`, not repeated `+`. Write an assertion message that gives the reason the condition should hold.

### Documentation

`C-CRATE-DOC` expects the crate root (`lib.rs`) to open with a `//!` comment describing what the crate is for, not just what its first module happens to contain. Every public item gets a `///` doc comment stating what it does from the caller's perspective; a doc comment that just restates the function's name in prose form (`/// Gets the name.` above `fn name(&self)`) adds nothing a reader didn't already have from the signature.

`C-FAILURE` asks for three specific sections on a public function, each only when it applies: `# Errors` describing the conditions under which a `Result`-returning function returns `Err`, `# Panics` describing when the function panics instead of returning an error, and `# Safety` on an `unsafe fn` stating the invariant the caller must uphold. A reader deciding whether they can call a function safely, or whether they need to handle a specific failure mode, shouldn't have to read the implementation to find out.

Doctests double as both documentation and a test that runs under `cargo test --doc`; `C-QUESTION-MARK` asks that a doctest use `?` and a `Result`-returning fictional `main`, not `.unwrap()`, so the example reads the way real calling code should:

```rust
/// Parses a duration string such as "1h30m".
///
/// # Errors
///
/// Returns [`ParseError`] if `input` is empty or malformed.
///
/// ```
/// # fn main() -> Result<(), my_crate::ParseError> {
/// let d = my_crate::parse_duration("1h30m")?;
/// assert_eq!(d.as_secs(), 5400);
/// # Ok(())
/// # }
/// ```
pub fn parse_duration(input: &str) -> Result<Duration, ParseError> { ... }
```

Write `//!` for a module or crate and `///` for an item, both in Markdown with proper capitalization and punctuation, and never generate them from a macro. Examples should cover the crate's functionality.

### Error handling

Rust splits errors into recoverable (`Result`) and unrecoverable (`panic!`). Treat a panic as a bug report, not a control-flow tool: reserve it for violated invariants that indicate the program is in a state it should never reach.

`panic::catch_unwind` hides a bug behind a recovered value, so it belongs only where unwinding must not cross a boundary, such as FFI or a thread pool. A `std` mutex is poisoned when a thread panicked while holding it, which leaves the data possibly half-updated; `.lock().expect("state mutex poisoned")` propagates the panic instead of reading through `PoisonError::into_inner`.

Library crates define typed errors so callers can match on the failure and decide what to do:

```rust
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("missing field: {0}")]
    MissingField(String),
    #[error("invalid value for {field}: {source}")]
    InvalidValue { field: String, #[source] source: std::num::ParseIntError },
}
```

Application crates that only need to report failure up to a human use `anyhow` or `eyre`, adding context at each call level with `.context("loading config")` so the final message reads as a chain of what was being attempted, not just the leaf cause.

`?` relies on a `From<E>` implementation to convert the inner error type into the function's return error type; write that `From` impl (or derive it with `thiserror`'s `#[from]`) instead of `.map_err(...)` at every call site.

`C-GOOD-ERR` sets the bar for a public error type: it implements `std::error::Error + Send + Sync + 'static` so it composes with `anyhow` and crosses thread boundaries, its `Display` message is lowercase with no trailing period, and it exposes the source error through `source()` (or `#[source]` with `thiserror`) rather than swallowing it.

A `Result` that is dropped on the floor hides real failures until they show up somewhere confusing.

### Concurrency and async

`std::thread` and `std::sync` (Mutex, RwLock, mpsc channels, atomics) cover CPU-bound and blocking work; an async runtime (commonly Tokio) covers I/O-bound work with many concurrent tasks. Do not mix the two carelessly: a blocking call inside an async task stalls every other task scheduled on that worker thread. Move blocking work to `spawn_blocking`, or to a dedicated `std::thread`, instead.

Holding a `std::sync::Mutex` guard across an `.await` point can deadlock the runtime, because the guard is not released while the task is suspended and another task cannot make progress toward releasing it. Drop the guard before the `.await`, or use an async-aware mutex when the critical section itself needs to await:

```rust
// bad: guard held across await
let mut state = self.state.lock().expect("state mutex poisoned");
state.update();
some_async_call().await; // still holding the lock

// good: guard dropped before await
{
    let mut state = self.state.lock().expect("state mutex poisoned");
    state.update();
}
some_async_call().await;
```

Prefer bounded channels; an unbounded channel turns a slow consumer into unbounded memory growth instead of natural backpressure. When writing a `select!` loop, check that every branch tolerates being cancelled mid-await without leaving shared state half-updated.

When mutable state really must be shared across threads, `Arc<Mutex<T>>` is the default; reach for atomics only for simple counters and flags where the ordering requirements are well understood.

### Resource handling

RAII is the default resource-management strategy: acquire a resource in a constructor and release it in `Drop`. A `Drop` implementation must never panic or fail (C-DTOR-FAIL), because a panic during unwinding aborts the process, and it must never block indefinitely (C-DTOR-BLOCK), because destructors run in places the caller does not control, including during unwinding.

For file and socket handles, prefer `?` at the point of acquisition over unwrapping, and close writers explicitly (or check the error from an explicit `flush`/`sync_all`) when a silently dropped error would hide a failed write.

Take `R: Read` and `W: Write` by value in APIs that consume the whole stream (C-RW-VALUE); this lets the caller pass an owned type or a `&mut` reference (since `&mut R` also implements `Read`) without the API needing two versions.

### Testing

Put unit tests in a `#[cfg(test)] mod tests` block next to the code they exercise; put integration tests that exercise the public API as a consumer would in the `tests/` directory. Doctests in public documentation double as usage examples and as tests; keep them realistic, not stripped down to the point of being misleading.

Name tests for the behavior they check, not the method name plus a number (`rejects_empty_input`, not `test1`). Use `#[should_panic(expected = "...")]` narrowly, and prefer a `Result`-returning test with `?` over `.unwrap()` in the test body for anything beyond a single assertion.

Run tests with `cargo test`; run `cargo test --doc` if a change touches doc examples. For unsafe code, run Miri (`cargo +nightly miri test`) where the project has it configured, since Miri catches undefined behavior that a normal test run does not.

### Performance

Measure before optimizing; `cargo bench` or a `criterion` benchmark tells you whether a change actually helps. Avoid needless allocation in hot paths: pass slices instead of collecting into a new `Vec`, and use `Cow<'_, str>` when a value is usually borrowed but occasionally needs to be owned.

Integer overflow panics in debug builds and wraps silently in release builds; do not depend on either behavior. Where overflow is a real possibility (arithmetic on user-controlled or externally sourced values), use `checked_add`/`checked_mul` and handle the `None` case, `saturating_*` when clamping is correct, or `wrapping_*` when wraparound is the intended semantic and the choice is documented.

### Security pitfalls

Treat every `unsafe` block as a security-relevant boundary: undefined behavior inside one is not contained to that block, the optimizer is free to assume the invariant holds everywhere in the program. Use `unsafe` only when safe code cannot do the job, and back a speed argument with a benchmark. Keep unsafe code small, encapsulated behind a safe API, and covered by tests (and Miri, where available). The 2024 edition denies a reference to a `static mut` (the `static_mut_refs` lint) and requires an `extern` block to be marked `unsafe extern`, where an item may be marked `safe` and an unmarked item stays unsafe to call; the compiler rejects or warns on both, so these no longer need a separate style rule, only a current edition.

Do not implement custom cryptography or ad hoc random-number generation; use audited crates for anything security-sensitive, and keep them up to date.

### Crates and workspace

A workspace from the start keeps package metadata, dependency versions and lints in one root manifest, so a second crate is one more member that inherits them instead of a copy that drifts. `[workspace.lints]` is respected from Rust 1.74. `"3"` is the resolver of the 2024 edition.

```toml
# Cargo.toml (workspace root)
[workspace]
members = ["crates/*"]
resolver = "3"

[workspace.package]
version = "0.1.0"
edition = "2024"
rust-version = "1.85"

[workspace.dependencies]
anyhow = "1"
clap = { version = "4", features = ["derive"] }

[workspace.lints.clippy]
unwrap_used = "warn"
dbg_macro = "warn"
```

```toml
# crates/orders-cli/Cargo.toml
[package]
name = "orders-cli"
version.workspace = true
edition.workspace = true

[dependencies]
anyhow.workspace = true
orders-core = { path = "../orders-core" }

[dev-dependencies]
test-support = { path = "../test-support" }

[lints]
workspace = true
```

Moving code between crates later rewrites import paths and manifests across the tree, so the layout is cheapest to settle before the first line.

```text
Cargo.toml            workspace root
crates/
  orders-cli/         binary
    src/main.rs       argument parsing, wiring, exit codes
    src/import.rs
    src/report.rs
  orders-core/        library: domain logic, no I/O
    src/lib.rs
  test-support/       library, used only as a dev-dependency
    src/lib.rs
```

A crate per binary gives each binary its own dependency list, so one binary's async runtime or TLS stack stays out of another's build. A thin `main.rs` keeps the logic in modules that unit tests reach directly, and leaves one place that turns errors into exit codes.

A crate boundary adds a manifest, a public API that needs documentation, and an edge in the dependency graph; a module adds none of these and can still become a crate when a reason appears. The four reasons are the cases where the boundary pays for itself: a second consumer needs the code without the rest of its current crate; a heavy dependency stays out of crates that do not use it; the privileged code offers the code that handles untrusted input only a small public API that can be reviewed; a domain core whose manifest has no I/O dependency cannot start doing I/O without a visible manifest change. A crate boundary limits what code can call, not what the process may do: both crates run with the same privileges, so privilege separation still needs a separate process or dropped privileges.

A `[dev-dependencies]` entry is compiled only for tests, examples and benchmarks, so a shared helper crate keeps fixtures and their dependencies out of the shipped binaries and spares each crate its own copy.

### Dependencies

Turn off default features (`default-features = false`) and opt back in only the features actually used; this shrinks build times and the attack surface of transitively pulled-in code. Commit `Cargo.lock` for binaries and libraries alike, since Cargo's own guidance has recommended committing it for libraries too since 2023: it pins the versions used in CI and by contributors, even though a downstream consumer that depends on the library resolves its own lockfile.

Checked-in generator output drifts from its input and hides the real change in review; `OUT_DIR` keeps `src/` to hand-written code. Emit a `cargo::rerun-if-changed` line for each input so Cargo reruns the script only when one changes.

Where the project has `cargo deny` or `cargo audit` configured, run them as part of the same check pass as `cargo test`; a dependency with a known vulnerability or an incompatible license is a build-breaking condition, not a warning to note and move past.

Avoid adding a dependency for something the standard library already does well; check `std` and the already-vendored dependencies before pulling in a new crate for string manipulation, simple parsing or basic collections.

### Tooling

Run these through the project's toolchain, typically `nix develop --command <tool> …`:

- `cargo fmt --check` — formatting, configured via `rustfmt.toml`.
- `cargo clippy --all-targets -- -D warnings` — lints; configure opt-in lint groups in `[workspace.lints.clippy]` or `[lints.clippy]` (`unwrap_used`, `dbg_macro`, `todo`, `indexing_slicing`, `missing_errors_doc`, `missing_panics_doc`, `arithmetic_side_effects`, `as_conversions` are common opt-ins for library and service code).
- `cargo test` — unit, integration and doc tests.
- `cargo +nightly miri test` — undefined-behavior checks for crates with unsafe code, where configured.

Clippy enforces several rules above. `borrowed_box`, `ptr_arg`, `should_implement_trait`, `wrong_self_convention`, `new_without_default` and `len_without_is_empty` warn by default. `exhaustive_enums` is an opt-in for library crates, and rustc's `missing_docs` is enabled with `missing_docs = "warn"` in `[workspace.lints.rust]` or `[lints.rust]`.

Clippy's lint groups: `correctness` (denies by default, these are almost always real bugs), `suspicious`, `style`, `complexity`, `perf` (warn by default), and `pedantic`, `restriction`, `nursery`, `cargo` (allow by default, opt in per project).

### Nix build

`buildDepsOnly` builds the dependencies once and every check reuses `cargoArtifacts`.

```nix
craneLib = (crane.mkLib pkgs).overrideScope (final: prev: {
  stdenvSelector = p:
    if p.stdenv.hostPlatform.isLinux
    then p.stdenvAdapters.useMoldLinker p.stdenv
    else p.stdenv;
});
commonArgs = {
  src = craneLib.cleanCargoSource ./.;
  strictDeps = true;
};
cargoArtifacts = craneLib.buildDepsOnly commonArgs;
package = craneLib.buildPackage (commonArgs // { inherit cargoArtifacts; });
checks = {
  clippy = craneLib.cargoClippy (
    commonArgs // { inherit cargoArtifacts; cargoClippyExtraArgs = "--all-targets -- -D warnings"; }
  );
  test = craneLib.cargoTest (commonArgs // { inherit cargoArtifacts; });
  fmt = craneLib.cargoFmt commonArgs;
};
```

`craneLib.cleanCargoSource` keeps only Cargo and Rust files, so a `build.rs` that reads other inputs (`.proto`, SQL, templates) needs them added to the source with `lib.fileset`.

`stdenvSelector` receives its own `p`, the package set for the platform being built; under cross-compilation that differs from the outer `pkgs`, so use `p.stdenv` there, not `pkgs.stdenv`. On Linux, give the dev shell the same linker:

```nix
devShells.default = craneLib.devShell.override {
  mkShell = pkgs.mkShell.override {
    stdenv =
      if pkgs.stdenv.hostPlatform.isLinux
      then pkgs.stdenvAdapters.useMoldLinker pkgs.stdenv
      else pkgs.stdenv;
  };
};
```

mold only links ELF binaries, so this stays Linux-only; other targets keep their platform's default linker.

### Default libraries

`tracing` is the default logging crate because it carries structured, span-scoped context through async code; `log` still fits a small synchronous library that doesn't want the dependency weight.

Existing `chrono` use in a codebase can stay.

`LazyLock` and `OnceLock` landed in `std` in Rust 1.80, so a lazily-initialized value no longer needs `lazy_static` or `once_cell`; keep either only where the crate already depends on it.

SeaORM is the default for SQL. It is async and runs on `sqlx`, so it shares the `tokio` runtime and the database drivers. When a query doesn't fit the entity API, build it with SeaORM's query builder (`sea_orm::sea_query`) instead of dropping to `sqlx`, and keep `Statement::from_sql_and_values` for the rare statement the builder can't express. Diesel is synchronous; avoid adding `diesel`.

For parallelism, `rayon` covers CPU-bound parallel iteration, the async runtime's own channels fit work already inside `tokio`, and std `mpsc` covers a simple single-consumer channel outside async code; `crossbeam-channel` earns its place only when a `select!`-style choice between multiple channels is needed.

### Anti-patterns

```rust
// bad: stringly-typed state
fn set_status(&mut self, status: &str) { self.status = status.to_string(); }

// good: the type system rules out invalid states
enum Status { Pending, Active, Closed }
fn set_status(&mut self, status: Status) { self.status = status; }
```

```rust
// bad: swallowing the error
fn write_log(path: &Path, line: &str) {
    let _ = std::fs::write(path, line);
}

// good: propagate it
fn write_log(path: &Path, line: &str) -> std::io::Result<()> {
    std::fs::write(path, line)
}
```

```rust
// bad: out-parameter
fn parse(input: &str, out_value: &mut i32, out_rest: &mut String) -> bool { .. }

// good: return the values
fn parse(input: &str) -> Result<(i32, String), ParseError> { .. }
```

## Review checklist

**Hard violations**
- A bare `.unwrap()`, or an `.expect()` that names no invariant, outside tests and examples.
- A function that signals failure through `Option` instead of `Result`.
- A glob import outside the three exceptions, or a `use` statement with a nested path inside `{}`.
- `panic::catch_unwind` outside an FFI or thread-pool boundary.
- Reading through a poisoned `std` mutex with `PoisonError::into_inner`.
- A trait defined only to group code.
- A `Result` discarded with `let _ =` instead of handled or propagated.
- An `unsafe` block with no `// SAFETY:` comment.
- A reference taken to a `static mut`.
- A `std::sync::Mutex` guard held across an `.await` point.
- A public error type that does not implement `std::error::Error`.
- A getter named `get_*`.
- A function signature taking `&String`, `&Vec<T>`, `&PathBuf`, `&Box<T>` or `&Option<T>` where `&str`, `&[T]`, `&Path`, `&T` or `Option<&T>` would do.
- Clippy or rustfmt run with lints or formatting disabled inline to pass a check that would otherwise fail.
- A function that reads or transforms one type's data written as a free helper, instead of a method or a standard trait implementation, when it isn't a constructor or a function with no single clear receiver.
- Two parameters or fields of the same primitive type with different meanings (an ID and an amount both `u32`).
- Money represented or computed in `f32`/`f64` instead of integer minor units or a decimal type.
- `.into()`, `.parse()` or a non-obvious `collect()` typed by turbofish or left to inference instead of an annotated binding.
- Generated code checked in or written under `src/` instead of produced by `build.rs` into `OUT_DIR`.
- A new Rust project without a workspace root manifest.
- A workspace member without `[lints] workspace = true`.
- A new crate without one of the named reasons: a second consumer, a dependency weight, a security boundary or a domain core tested without I/O.

**Judgment calls**
- Whether same-role parameters of one type (`from`, `to`) need a struct or parameter object with named fields.
- Whether a bare primitive standing in for an ID, a unit or another domain concept deserves its own newtype.
- Whether a dependency's transitive feature set is worth the build-time and audit cost.
- Whether a `.clone()` reflects a real ownership need or a borrow-checker workaround.
- Whether an `Rc` or `Arc` is needed or unique ownership and borrowing would do.
- Whether a library function should return `impl Iterator` instead of a `Vec`.
- Whether an iterator chain has grown too long to read.
- Whether accessor and initializer names follow the Detail conventions.
- Whether a pure function or an error type lacks `#[must_use]`.
- Whether an error should be a typed enum variant or folded into a generic "other" case.
- Whether async cancellation safety in a `select!` loop has been verified or merely assumed.
- Whether `Box<dyn Trait>` is justified or a generic would do without runtime cost.
- A dependency other than the Defaults table's pick for a job the table covers, without a stated reason.
- A Rust project built outside crane, or mold missing on a Linux target.
- Whether `main.rs` has grown past wiring and should be split into modules.
- Whether a module has grown a seam that deserves a crate.
- Whether a shared crate forces a dependency on consumers that do not need it.

## Sources

- Rust API Guidelines checklist: https://rust-lang.github.io/api-guidelines/checklist.html
- Google Rust style guide: https://google.github.io/styleguide/rustguide.html
- blessed.rs, curated crate recommendations: https://blessed.rs/crates
- SeaORM custom queries and raw statements: https://www.sea-ql.org/SeaORM/docs/advanced-query/custom-select/
- Cargo reference, workspaces: https://doc.rust-lang.org/cargo/reference/workspaces.html
- Rust 2024 Edition Guide: https://doc.rust-lang.org/edition-guide/rust-2024/index.html
- Clippy lints: https://rust-lang.github.io/rust-clippy/master/index.html
- The Rust Book (error handling ch. 9, fearless concurrency ch. 16): https://doc.rust-lang.org/book/
- Rustonomicon (unsafe): https://doc.rust-lang.org/nomicon/
- std docs on `Error`, `From`, `?`: https://doc.rust-lang.org/std/error/trait.Error.html
- crane docs: https://crane.dev/
- crane, overriding the stdenv (mold linker): https://github.com/ipetkov/crane/blob/master/docs/overriding-stdenv.md
