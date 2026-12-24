# TypeScript

Target TypeScript 6.0 or newer with `strict` enabled, ES2022+ syntax, and the current Node LTS (Node 26) unless the project's `package.json`/`tsconfig.json` says otherwise. Sections marked "(JS and TS)" apply equally to plain JavaScript files, "(TS only)" needs TypeScript's type system, and the unmarked sections apply to both. The repository's own documented standards and its `tsconfig.json`, `eslint` config and formatter win over this file; follow nearby code first, and let `tsconfig.json`/`package.json` decide which syntax and libraries are actually available.

## Rules

### Language basics (JS and TS)
- `const` by default, `let` only when reassigned, never `var`; one variable per declaration.
- `===`/`!==` always; `== null` is the one allowed use of `==`, to cover both `null` and `undefined`.
- `for...of` over arrays and iterables; never `for...in` on an array; `Object.entries`/`keys`/`values` for plain objects.
- Never `eval`, `new Function`, `with`, `debugger`, or a reassigned built-in prototype.
- `Promise.all` for independent async work, `Promise.allSettled` when partial failure is acceptable; never an `async` callback passed to `Array.prototype.forEach`.
- Every `Promise` is awaited, returned, `.catch`ed, or explicitly discarded with `void` (typescript-eslint `no-floating-promises`).
- `AbortController`/`AbortSignal` (`AbortSignal.timeout(ms)`) for cancellation and timeouts on fetches and long-running work.
- Build DOM output with `textContent`, never `innerHTML`, `dangerouslySetInnerHTML`, or `document.write`, unless the value is fully trusted and already sanitized.
- Use template literals (`` `${x}` ``) instead of string concatenation; no string-built HTML or SQL.
- Keep a function that operates on a type in the module that defines the type, or as a class method where the codebase uses classes; avoid a grab-bag `utils.ts` of helpers that take the object as the first argument. A module-level function is fine when there's no natural owner for it.
- Release every resource (file handle, lock, connection, timer) in `finally` or with `using`/`await using`.

### Control flow (JS and TS)
- One blank line before an `if`, `for`, `while`, or `switch`, or before the comment attached to it, unless the statement opens its block or continues the line above (`else`, a `case`, an assignment, an open bracket, a decorator). A block's closing `}` is followed directly by the next plain statement, except the function's final `return`.
- One blank line after a run of `const` or `let` declarations, unless the block ends there. One blank line before the function's final `return`, even after a closing `}`, unless it is the only statement in the body.
- Use a guard clause and an early `return` instead of nesting the rest of a function inside an `if`.

### Types (TS only)
- Enable `strict`; treat `noUncheckedIndexedAccess`, `noImplicitOverride`, `noFallthroughCasesInSwitch`, `noImplicitReturns` as defaults unless the project's `tsconfig.json` already made that call.
- `unknown` over `any`; an `any` carries a comment saying why it's there.
- Parse untrusted input (network, files, env, `JSON.parse`) into a validated type; don't cast `unknown` with `as`.
- Avoid `as` and `!`; narrow at runtime instead (typescript-eslint `no-non-null-assertion`). The one accepted `as` is the cast inside a branded type's constructor, applied after the constructor has checked the invariant.
- Let inference handle trivial locals; annotate exported function return types and non-trivial expressions.
- Optional fields as `x?: T`, not `x: T | undefined`; no nullable type aliases.
- Discriminated unions with an exhaustive `switch`; add a `default` branch that assigns to `const _exhaustive: never = x`.
- `readonly` on fields, and `readonly T[]`/`ReadonlyArray<T>` on array parameters the function doesn't mutate.
- `import type` for type-only imports.
- Throw only `Error` subclasses, via `new Error(msg, { cause })`; catch as `unknown` and narrow before use; an empty catch carries a comment.
- Give an ID, a unit, an amount of money, or a validated string its own branded type (`type UserId = string & { readonly __brand: "UserId" }`) when it crosses a function boundary or could be confused with a same-typed parameter; add a validating constructor only when the type has an invariant to check, and use a string literal union for a closed set. Money is never a fractional `number`: integer minor units (`bigint` or an integer `number`) or a decimal library. Never give two parameters of the same primitive type different meanings. In plain JS, use a validated factory function and a JSDoc type instead.

### Modules and exports
- ESM only; no `require` in TypeScript source, no `namespace`.
- Named exports over a default export; match whatever the repository already does.
- Group imports as Node built-ins, then external packages, then the project's own modules, separated by a blank line, unless a linter already sorts them.

### Security (Node)
- `child_process.execFile`/`spawn` with an argument array; never `exec` with interpolated input.
- Parameterized queries for SQL; never a string-built query.
- `crypto.randomUUID()`/`crypto.getRandomValues()` for tokens, never `Math.random()`; `crypto.timingSafeEqual` to compare secrets.
- Resolve paths built from user input with `path.resolve`, then check `resolved === base || resolved.startsWith(base + path.sep)`; a plain `startsWith(base)` lets `/srv/data-evil` pass a `/srv/data` base.
- Never spread or merge an untrusted object into a plain object; reject `__proto__`/`constructor`/`prototype` keys, or parse into a `Map`.

### Tooling
- Run the checks the task names. When it names none, run `tsc --noEmit`, the project's eslint (typescript-eslint type-checked config where configured) and the formatter.
- Commit the lockfile. Generate code (OpenAPI or GraphQL types, an ORM client, protobuf stubs) with a script the build runs, into a gitignored directory; build output (`dist/`) is not checked in either.

### Defaults

Standard library first; when it isn't enough, use the default below. A new dependency still needs a reason. Last reviewed: 2026-11.

| Job | Default | Alternative or avoid |
|---|---|---|
| HTTP client | global `fetch` | `undici` for pooling/streaming |
| Validation | Zod | Valibot for bundle size |
| Testing | Vitest | `node:test` for small packages with no dependencies; avoid adding Jest |
| Logging | pino | — |
| Date/time | `Temporal` (Node 26+), else date-fns | avoid moment |
| SQL | Drizzle or Kysely | avoid Prisma on large schemas |
| CLI | `node:util` `parseArgs` | commander for multi-command CLIs |
| Package manager | the repo's lockfile decides; pnpm for new projects | — |
| Utilities | platform APIs | avoid lodash in new code |

## Detail

### Naming and layout

`camelCase` for variables and functions, `PascalCase` for classes, types and interfaces, `UPPER_SNAKE_CASE` for module-level constants that are never reassigned. A boolean reads as a question: `isReady`, `hasItems`, `canRetry`. Keep one concept per file where the codebase already does that; don't force a split the surrounding code doesn't use.

Prefer an `interface` for an object shape that might be extended or implemented, and a `type` alias for a union, a mapped type, or anything that needs the extra expressiveness `interface` lacks. Both compile to nothing at runtime; pick whichever a reader would recognize faster in context.

### Types and API design

TypeScript and JavaScript code is often function-oriented rather than class-oriented, so keeping behavior with its type does not mean turning every function into a method; it means the module that defines a type keeps the functions that operate on it. A `utils.ts` that collects unrelated helpers taking an object as their first argument is the same problem in a different shape: a reader looking at `User` has no reason to think of checking `userUtils.ts` for what it can do.

```ts
// bad: grab-bag utils module, object passed in as the first argument
// utils.ts
export function formatUserName(user: User): string {
  return `${user.lastName}, ${user.firstName}`;
}

// good: the function lives in the module that defines the type
// user.ts
export interface User {
  firstName: string;
  lastName: string;
}

export function formatUserName(user: User): string {
  return `${user.lastName}, ${user.firstName}`;
}
```

A `string` or `number` used for an ID, a unit, or an amount of money lets a caller pass any string or number in that position, matching the declared type but not the meaning. A branded type turns a value of the wrong kind into a compile error while still erasing to a plain string or number at runtime:

```ts
// bad: two ids of the same type, easy to swap at a call site, and money as a plain number
function transfer(fromAccountId: string, toAccountId: string, amountCents: number): void { ... }

// good: branded types catch a mismatched kind of value, such as an amount passed where an id belongs
type AccountId = string & { readonly __brand: "AccountId" };
type Cents = number & { readonly __brand: "Cents" };

function parseAccountId(value: string): AccountId {
  if (!/^acc_[a-z0-9]+$/.test(value)) throw new Error(`invalid account id: ${value}`);
  return value as AccountId;
}

// from and to still share the AccountId type, so the brand alone doesn't stop them being
// swapped positionally; naming them in an options object does
function transfer(options: { from: AccountId; to: AccountId; amountCents: Cents }): void { ... }
```

Narrow instead of asserting. A type guard or a discriminated union survives a refactor that changes the shape of the data; an `as` assertion or a `!` non-null assertion just tells the compiler to stop checking, and the check silently goes stale:

```ts
// bad: assertion papers over a shape the compiler can't verify
function getName(user: unknown): string {
  return (user as { name: string }).name;
}

// good: narrow, then use
function isUser(value: unknown): value is { name: string } {
  return typeof value === "object" && value !== null && "name" in value
    && typeof value.name === "string";
}

function getName(user: unknown): string {
  if (!isUser(user)) throw new Error("not a user");
  return user.name;
}
```

Treat every value crossing a trust boundary, JSON from a network response, a file, an environment variable, as `unknown` until a validator (the project's `zod`/`valibot`, or a hand-written guard) confirms its shape. Casting the parsed JSON straight to a type is the same problem as the example above, just with a bigger blast radius: a payload shape change becomes a runtime `undefined.property` crash instead of a caught validation error.

Discriminated unions plus an exhaustive `switch` catch a missed case at compile time instead of at runtime:

```ts
type Shape =
  | { kind: "circle"; radius: number }
  | { kind: "square"; side: number };

function area(shape: Shape): number {
  switch (shape.kind) {
    case "circle":
      return Math.PI * shape.radius ** 2;
    case "square":
      return shape.side ** 2;
    default: {
      const _exhaustive: never = shape;
      return _exhaustive;
    }
  }
}
```

Add a new variant to `Shape` later, and this `switch` fails to compile until every consumer handles it. `satisfies` checks a literal against a type without widening it, which keeps the narrow literal type available afterward:

```ts
const config = {
  retries: 3,
  backoffMs: 100,
} satisfies Record<string, number>;
```

Prefer `readonly` fields and `ReadonlyArray<T>`/`readonly T[]` parameters for anything the function only reads; don't mutate an argument the caller still holds a reference to. Copy with a spread or `structuredClone` before changing a value that came in as a parameter.

### Error handling

Throw `Error` subclasses, never a string, a number, or a plain object (typescript-eslint `only-throw-error`); a thrown non-`Error` loses the stack trace and breaks anything downstream that expects `.message`. Use the `cause` option to keep the original failure attached when wrapping:

```ts
try {
  await writeFile(path, data);
} catch (err) {
  throw new Error(`failed to write ${path}`, { cause: err });
}
```

`catch` binds its parameter as `unknown` under `strict`; narrow before touching it instead of assuming it's an `Error`:

```ts
try {
  risky();
} catch (err) {
  const message = err instanceof Error ? err.message : String(err);
  logger.error(message);
}
```

An empty `catch` block that intentionally swallows an error still needs a comment saying why; a silent, unexplained empty catch is indistinguishable from a bug during review.

### Concurrency and async

Run independent async work with `Promise.all` instead of awaiting each call in turn; sequential `await`s pay each operation's latency one after another for no reason:

```ts
// bad: three round trips, one after another
const a = await fetchA();
const b = await fetchB();
const c = await fetchC();

// good: all three run concurrently
const [a, b, c] = await Promise.all([fetchA(), fetchB(), fetchC()]);
```

Use `Promise.allSettled` instead when one failure shouldn't cancel the others, for example fanning a notification out to several independent channels. `Array.prototype.forEach` never awaits its callback, so an `async` function passed to it fires without anyone waiting for it or catching its rejection; use a `for...of` loop with `await`, or `Promise.all` with `.map`, instead:

```ts
// bad: forEach discards the promises; errors become unhandled rejections
items.forEach(async (item) => {
  await process(item);
});

// good
await Promise.all(items.map((item) => process(item)));
```

Every promise needs a destination: `await` it, `return` it, `.catch` it, or mark it as deliberately unawaited with `void promise` (typescript-eslint `no-floating-promises`). A dropped promise's rejection surfaces as an unhandled-rejection crash somewhere unrelated to where it happened. Pass an `AbortSignal` down through anything that can outlive its caller's interest in the result:

```ts
async function fetchWithTimeout(url: string, ms: number): Promise<Response> {
  return fetch(url, { signal: AbortSignal.timeout(ms) });
}
```

### Resource handling

Close what you open. A `fetch` response body, a file handle from `node:fs/promises`, or a database connection needs a `finally` (or `using`, where the runtime and `tsconfig` target support explicit resource management) that releases it on every exit path, including a thrown error:

```ts
const handle = await fs.open(path, "r");
try {
  return await handle.readFile();
} finally {
  await handle.close();
}
```

An event listener or a `setInterval` registered on a long-lived object (a DOM element, a Node `EventEmitter`) needs a matching removal when the owner goes away; an accumulating set of listeners is a memory leak that only shows up under load.

### Testing

Use the project's existing runner and don't introduce a second one. Test through the public API, not internal state, so a refactor that keeps behavior doesn't break the test suite. Prefer fake timers (`vi.useFakeTimers()` or equivalent) over a real `setTimeout`/sleep in a test; a sleep-based test is slow and occasionally flaky under load. `AbortController` makes a timeout path testable without a real clock:

```ts
declare function fetchWithSignal(url: string, signal: AbortSignal): Promise<Response>;

it("rejects with an AbortError when the signal aborts", async () => {
  const controller = new AbortController();
  const promise = fetchWithSignal("https://example.test/data", controller.signal);
  controller.abort();
  await expect(promise).rejects.toMatchObject({ name: "AbortError" });
});
```

### Performance

Avoid an `O(n²)` pattern hiding in `.filter().map()` chains over large arrays when a single loop or a `Map`-based lookup does the same work once; profile before restructuring, since premature restructuring for performance usually just costs readability. Reuse a `Map`/`Set` for repeated membership checks rather than `Array.prototype.includes` inside a loop, which is `O(n)` per call.

### Security pitfalls

`innerHTML` and `dangerouslySetInnerHTML` interpret their input as markup; feeding either one anything derived from user input is a stored or reflected XSS vector even with escaping applied inconsistently upstream. Use `textContent` for text, and a sanitizer library only when the content needs to allow a markup subset (OWASP DOM-based XSS Prevention Cheat Sheet).

```ts
// bad: untrusted content interpreted as HTML
el.innerHTML = `<span>${untrustedName}</span>`;

// good
const span = document.createElement("span");
span.textContent = untrustedName;
el.replaceChildren(span);
```

`child_process.exec` runs its argument through a shell, so string-interpolating any part of it from user input is a command-injection vector; `execFile`/`spawn` with an argument array never invokes a shell and treats every element as a literal argument (OWASP Node.js Security Cheat Sheet):

```ts
// bad: shell interprets metacharacters in userInput
exec(`convert ${userInput} out.png`);

// good: arguments passed literally, no shell involved
execFile("convert", ["--", userInput, "out.png"]);
```

`execFile`/`spawn` skip the shell but still hand `userInput` to `convert` as an option if it starts with `-`; the `--` marks the end of options (or prefix the value with `./` when the tool doesn't support `--`).

Spreading or `Object.assign`-ing an untrusted object into another plain object can set `__proto__` and pollute `Object.prototype` for the entire process if the untrusted object has that key; reject `__proto__`/`constructor`/`prototype` keys during parsing, or deserialize into a `Map` instead of a plain object. Use `crypto.randomUUID()` or `crypto.getRandomValues()` for anything that becomes a token, session ID, or key; `Math.random()` is not cryptographically secure and its output is predictable. Compare secrets (tokens, HMACs) with `crypto.timingSafeEqual`, not `===`, to avoid a timing side channel.

### Dependencies

Commit the lockfile (`package-lock.json`, `pnpm-lock.yaml`, or equivalent) so every install resolves to the same versions. Prefer a platform API over a dependency where one exists: `fetch` over an HTTP client library, `URL`/`URLSearchParams` over a query-string parser, `structuredClone` over a deep-clone library, `node:test` over a test framework for a small package. Each dependency is an ongoing supply-chain and maintenance liability, not a one-time cost.

### Tooling

Run these through the project's toolchain, typically `nix develop --command <tool> …`:

- `tsc --noEmit` — type checking without emitting output.
- `eslint .` with the typescript-eslint type-checked config where the project has it — catches floating promises, unsafe `any` usage, and misused promises that `tsc` alone doesn't flag.
- `prettier --check .` (or `biome format .` if that's what the project uses; it reports without writing, and `--write` applies) — formatting.
- The project's test command (`vitest run`, `jest`, `node --test`).

### Default libraries

Node 26 is the current long-term support release (since October 2026) and has `Temporal` without a flag; Node 24, now in maintenance, does not. Check the target runtime before using `Temporal`, and use date-fns where it isn't available; avoid moment either way.

Drizzle or Kysely are the defaults for typed SQL access. Prisma's generated client and migration model get heavy on a large schema, so avoid it there.

### Anti-patterns

```ts
// bad: any leaks through the whole call chain
function handle(payload: any) {
  return payload.items.map((i: any) => i.value);
}

// good: validate at the edge, typed from there on
function handle(payload: unknown): number[] {
  const parsed = payloadSchema.parse(payload);
  return parsed.items.map((i) => i.value);
}
```

```ts
// bad: non-null assertion hides a real possibility
const user = users.find((u) => u.id === id)!;
console.log(user.name);

// good: handle the missing case
const user = users.find((u) => u.id === id);
if (!user) throw new Error(`no user with id ${id}`);
console.log(user.name);
```

```ts
// bad: string enum values guessed from usage, no exhaustiveness check
function label(status: string): string {
  if (status === "active") return "Active";
  if (status === "done") return "Done";
  return "Unknown";
}

// good: literal union, exhaustive switch, compiler enforces new cases
type Status = "active" | "done";

function label(status: Status): string {
  switch (status) {
    case "active":
      return "Active";
    case "done":
      return "Done";
    default: {
      const _exhaustive: never = status;
      return _exhaustive;
    }
  }
}
```

## Review checklist

**Hard violations**
- `any` with no comment explaining why it's needed.
- A cast (`as`) or non-null assertion (`!`) standing in for a real narrowing check.
- A promise neither awaited, returned, `.catch`ed, nor explicitly voided.
- An `async` callback passed to `Array.prototype.forEach`.
- `innerHTML`, `dangerouslySetInnerHTML`, or `document.write` fed anything derived from user input.
- `child_process.exec` (or a shell string) built with interpolated user input, instead of `execFile`/`spawn` with an argument array.
- A SQL query built with string concatenation or interpolation instead of parameters.
- `Math.random()` used for a token, session ID, or key.
- An untrusted object spread or assigned into a plain object without guarding `__proto__`/`constructor`/`prototype`.
- A resource (file handle, DB connection, fetch response body) opened without a matching `finally`/`using` release on every exit path.
- Network or long-running work with no timeout or `AbortSignal`.
- A function that works on one type's data written as a helper in an unrelated utils module instead of living with the type.
- Two parameters or fields of the same primitive type with different meanings (an ID and an amount both `number`/`string`).
- Money as a fractional `number` instead of integer minor units or a decimal library.

**Judgment calls**
- Whether a type belongs in an `interface` or a `type` alias.
- Whether default exports or named-only exports match what the repository already does.
- Whether an `any` is unavoidable or a validator would remove it.
- Whether `Readonly<>` wrappers beyond the rule's fields and array parameters are worth the ceremony.
- Whether same-role parameters of one type (`from`, `to`) need an options object with named fields.
- Whether introducing a validation library (`zod`, `valibot`) is justified versus a hand-written guard for a small shape.
- Whether a performance rewrite is backed by a profile or just a hunch.
- Whether a primitive used for an id, a unit, or another domain concept should get its own type, given how far it travels through the code and what it could be confused with.
- A dependency other than the Defaults table's pick, chosen for a job the table covers, without a stated reason.

## Sources

- Google TypeScript Style Guide: https://google.github.io/styleguide/tsguide.html
- TSConfig reference (`strict` and related): https://www.typescriptlang.org/tsconfig/#strict
- typescript-eslint rules: https://typescript-eslint.io/rules/
- TypeScript handbook, narrowing: https://www.typescriptlang.org/docs/handbook/2/narrowing.html
- MDN JavaScript guide (Promises, modules, equality): https://developer.mozilla.org/en-US/docs/Web/JavaScript/Guide
- OWASP DOM-based XSS Prevention Cheat Sheet: https://cheatsheetseries.owasp.org/cheatsheets/DOM_based_XSS_Prevention_Cheat_Sheet.html
- OWASP Node.js Security Cheat Sheet: https://cheatsheetseries.owasp.org/cheatsheets/Nodejs_Security_Cheat_Sheet.html
- Node.js v26.0.0 release notes: https://nodejs.org/en/blog/release/v26.0.0
- Zod: https://zod.dev
