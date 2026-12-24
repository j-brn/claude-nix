# Structure

Language-independent rules for how code is cut into crates, packages, modules and files. The rules apply at each of those levels. The planned layout stays in the plan; no module map file is written to the repository.

## Rules

**Cut and names**
- Cut crates and packages along domain concepts and name each for what it holds. `utils`, `helpers`, `common`, `misc`, `manager`, `tables` or a language name say nothing.
- A crate or package that holds several concepts cuts its modules the same way: one module per concept, named for it. Modules named `entity`, `db`, `store` or `routes` break the naming and technology-cut rules.
- Exempt: the wiring binary, the adapter to one framework or transport, generated code, test support and framework directories.
- Keep a concept's types, rules and storage together, never split by technology.

**External resources**
- Set up connection, client and migrations once.
- Inside each concept, one file talks to the resource. It holds the queries and the decisions that must be atomic with a write (a conditional update, a counter upsert).
- Write all other deciding code (validation, eligibility, arithmetic) as functions of values.
- Build no query, path or request in an entry point or transport code. It parses, calls a concept and formats.

**Dependencies**
- No dependency cycle between crates, build modules or source packages.
- Do not re-export another crate's or a sibling's items. A module root may re-export its own children.
- Write no wrapper that only forwards, unless it is how one implementation is shared.

**Size**
- At most 500 lines per non-test source file, 80 per function, 800 per test file. Count a file with an inline test module up to that module. Generated files, migrations, markup and data tables are exempt from the function limit.
- Split along responsibility, never by line count, and never extract a helper only to shorten a function.

**One place**
- A rule, constant, format or helper exists once. Search before writing one. When the helper you need lives in a file another work package owns, stop and report instead of copying it.
- Test builders, fixtures and harness setup exist once per project.

**Library first**
- Before hand-writing parsing, serialization, validation, query building, retry, failover, encoding or a protocol client, check the manifest, the Defaults table, then the registry. Hand-write only when none fits, and name the search in the report.

**Generated and vendored files**
- The build produces or fetches them. A checked-in copy is an exception.

**Contracts**
- A field, message kind, config key or public function has a writer and a reader, in this change, in existing code or in a named later work package. Use one representation per contract.

**Exceptions**
- List every exception, with its reason, in the report. The reviewer checks each reason; nobody approves their own exception.

## Detail

### Concept cut

A module named for a technology (`database`, `models`, `handlers`) splits every concept in two, and each change to a concept then touches both halves. Concepts that reference each other or change in one transaction belong in one module.

```text
# wrong: cut by technology
db/        orders.rs  invoices.rs  accounts.rs
models/    orders.rs  invoices.rs  accounts.rs
http/      orders.rs  invoices.rs  accounts.rs

# right: cut by concept
orders/    types  rules  storage
invoices/  types  rules  storage
accounts/  types  rules  storage
web/       adapter to the HTTP framework
app/       binary that wires the concepts
```

A directory a framework requires is exempt, for example `migrations/` or `src/main/resources`.

### Storage file inside a concept

A decision belongs in the storage file when the check and the write have to happen in one statement or transaction. Anything that only compares or computes on values belongs outside it.

```text
# storage file: atomic with the write
UPDATE accounts SET balance = balance - :amount
 WHERE id = :id AND balance >= :amount        -- conditional update
INSERT INTO invoice_counters ... ON CONFLICT DO UPDATE ...  -- counter upsert

# rules file: values in, values out
fn within_quota(used: u64, limit: u64, requested: u64) -> bool
fn next_state(current: OrderState, event: OrderEvent) -> Option<OrderState>
```

The quota comparison on values is a rule. The conditional update that stops two requests from overspending is storage.

### Re-exports

A module that re-exports a sibling's or another crate's items gives callers two paths to the same item and hides who owns it.

```text
// wrong: orders re-exports items it does not own
pub use invoices::Invoice;
pub use db::Pool;

// right: orders re-exports its own children
pub use self::order::Order;
```

### Size limits

A 430-line implementation followed by 300 lines of inline tests is a 430-line source file. A file over a limit needs a split along responsibility or a reason in the report. A split into `part1` and `part2`, or a helper called from one place that exists to bring a function under 80 lines, does not satisfy the rule.

### Library first

A report that hand-writes code names the search, for example: "Hand-wrote retry with backoff. Searched `Cargo.toml` (no retry crate), the Defaults table (none) and crates.io for `retry`, `backoff` and `exponential backoff`. The candidates did not support cancellation, which the caller needs." A report that says only "no library exists" does not meet the rule.

### Exceptions

An exception is a departure from a rule above, such as a 700-line file or a query in an entry point. Write each as the rule, the place and the reason. The reason has to be specific to the case ("the vendor schema is one 900-line data table"); "consistent with the surrounding code" or "the sandbox cannot fetch it" is not enough.

## Review checklist

An audit of a whole tree counts every item over a limit, whoever added it, and treats a departure from a rule as a finding whatever reason the file gives for it.

**Hard violations**
- A file or function over the limit that this diff created or grew, without an exception in the report.
- A re-export of another module's or a sibling's items.
- A wrapper that only forwards.
- A query, path or request built in an entry point or transport code.
- A copied helper, constant or fixture.
- A checked-in generated file.
- A contract member with no writer or no reader.
- A dependency cycle between crates, build modules or source packages.
- A hand-written parser, validator, query builder, retry or protocol client with no search named in the report.
- An exception missing from the report.

**Judgment calls**
- Whether a module's name says what it holds.
- Whether a concept is cut in two by technology, or two concepts share one module.
- Whether a decision sits in the storage file because it must be atomic with a write, or only because it was convenient.
- Whether a split follows a responsibility or only the line count.
- Whether a new module, abstraction or dependency solves a problem that exists now.
- Whether a stated reason for an exception is specific to the case.
