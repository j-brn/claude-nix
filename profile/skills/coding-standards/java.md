# Java

Target Java 21 or newer for new code; Java 25 is the current LTS. The repository's own documented standards and its formatter or linter configuration win over this file; match the conventions of the surrounding code before reaching for a rule here. The build file (Gradle or Maven) decides which language features and dependencies are available, including the language level and any preview features.

## Rules

**Naming (Google Java Style)**
- No special prefixes or suffixes: no `mName`, `s_name`, `IFoo` (5.1).
- Packages lowercase, no underscores (5.2.1).
- Classes are UpperCamelCase nouns; test classes end in `Test` (5.2.2).
- Methods are lowerCamelCase verbs (5.2.3).
- Constants are UPPER_SNAKE_CASE, and only for `static final` fields holding deeply immutable data (5.2.4).
- Fields and locals are lowerCamelCase, even when `final` (5.2.5, 5.2.7).
- Type parameters are `T`, `T2`, or a descriptive `RequestT` (5.2.8).
- Treat acronyms as words: `XmlHttpRequest`, `customerId`, not `XMLHTTPRequest` (5.3).

**Imports and layout**
- No wildcard imports, static or otherwise (3.3.1).
- Never statically import a nested class (3.3.4).
- One top-level class per file; keep overloads contiguous and order members by what they do, not when they were added (3.4.1, 3.4.2.1).

**Control flow**
- One blank line before an `if`, `for`, `while`, or `switch`, or before the comment attached to it, unless the statement opens its block or continues the line above (`else`, a `case` label, an assignment, an open bracket, an annotation). A block's closing brace is followed directly by the next plain statement, except the function's final `return`.
- One blank line after a run of local variable declarations, unless the block ends there. One blank line before the function's final `return`, even after a closing brace, unless it is the only statement in the body.
- Use a guard clause and an early `return` instead of nesting the rest of a method inside an `if`.

**Language use**
- Annotate every override with `@Override` (6.1).
- Never swallow a caught exception silently; if there's truly nothing to do, say why in a comment (6.2).
- Access static members through the class name, not an instance reference (6.3).
- Never override `finalize` (6.4).
- Make every `switch` exhaustive; comment intentional fall-through in old-style switches (4.8.4).
- Put a function that works on a type's data on that type as an instance method, not a static `XUtils`/`XHelper` helper that takes the value as its first argument; implement `Comparable`, `toString()`, and a static factory (`of`/`parse`) on the type itself instead of a free helper. A static method still belongs when there's no clear receiver: it combines unrelated types, or is a factory idiom the language expects static.
- Use records for immutable data carriers, including a domain type that crosses a function boundary or could be confused with a same-typed parameter (`record UserId(UUID value)`, `record Money(BigDecimal amount, Currency currency)`); add a compact constructor to validate an invariant only when the type has one to check. Prefer `Duration` over a bare `long seconds` field, and never give two fields or parameters of the same primitive type different meanings (`String accountId, String currency`). Money is never a `float` or `double`: `BigDecimal` or integer minor units.
- Model closed hierarchies with sealed interfaces, records, and an exhaustive pattern-matching `switch` with no `default` branch.
- Use `instanceof` pattern matching instead of a cast.
- Use `var` only when the assigned type is obvious from the right-hand side.
- Give every public or protected class and member a Javadoc summary fragment, except overrides and self-explanatory members (7).

**Immutability and nulls**
- Favor `final` fields; build defensive copies with `List.of`, `Map.of`, or `List.copyOf`.
- Avoid mutable static state; where the design needs a cache or registry, guard it for concurrency (`ConcurrentHashMap`, an `AtomicReference`) rather than leaving it a bare mutable field.
- Never return null for a collection; return an empty one.
- Use `Optional` only as a return type, never as a field, a parameter, or a collection element.
- Call `Objects.requireNonNull` at API edges.
- Follow the project's nullness annotations (for example JSpecify) where they're present.

**Errors**
- Use unchecked exceptions for programming errors; reserve checked exceptions for failures the caller can recover from.
- Never catch `Exception` or `Throwable` broadly except at the top of a request handler or `main`.
- Keep the cause when wrapping an exception: `new XException(msg, e)`.
- Use try-with-resources for every `AutoCloseable`.
- Never swallow `InterruptedException`; restore the flag with `Thread.currentThread().interrupt()`.

**Concurrency**
- Write virtual-thread code as plain blocking thread-per-request code; don't force it into a reactive style.
- Never pool virtual threads; create them with `Executors.newVirtualThreadPerTaskExecutor()` in try-with-resources.
- Cap concurrency against a resource with a `Semaphore`, not a small fixed thread pool.
- Don't cache expensive mutable state in `ThreadLocal`; share an immutable instance instead (`DateTimeFormatter`).
- Before JDK 24, don't block inside `synchronized` on a virtual thread; use `ReentrantLock` for long blocking sections.
- Reach for `java.util.concurrent` over `wait`/`notify`, and shut down every executor you create.

**Security**
- Use `PreparedStatement` with bound parameters; never concatenate SQL or JPQL.
- Never deserialize untrusted data with `ObjectInputStream`; add a serialization filter where deserialization can't be avoided.
- Disable external entity resolution on every XML parser.
- Use `SecureRandom` for tokens, never `Random`.
- Build subprocess commands with `ProcessBuilder`'s argument list, never a shell string.
- Validate file paths against traversal by resolving with `toRealPath()` (normalize first if the path may not exist yet) and checking `startsWith(base)` against a `base` resolved the same way; `normalize()` alone does not follow symlinks.

**Testing and tooling**
- Write tests with JUnit 6 (or 5 in an existing build) and the project's assertion library (often AssertJ); one behavior per test.
- Never use `Thread.sleep` in a test.
- Run the checks the task names. When it names none, run the configured formatter and linter (google-java-format, usually through Spotless; Error Prone or SpotBugs) and the tests.
- Generate sources in the build, through an annotation processor or a Gradle or Maven plugin (jOOQ, protobuf, OpenAPI), into the build directory (`build/generated`, `target/generated-sources`), never under `src/`.

### Defaults
Standard library first; the table below names the exceptions where it isn't enough. Last reviewed: 2026-11.

| Job | Default | Alternative or avoid |
|---|---|---|
| HTTP client | `HttpClient` | OkHttp when the JDK client lacks a needed feature |
| JSON | Jackson 3 (new), 2 (existing) | Gson in existing code only |
| Logging | SLF4J + Logback | avoid `System.out`, direct Log4j API use |
| CLI | picocli | — |
| Testing | JUnit 6, AssertJ, Mockito 5, Testcontainers | avoid JUnit 4 in new code |
| Boilerplate | records | avoid adding Lombok |
| SQL | jOOQ, JDBC, `JdbcClient` | avoid heavy ORM for simple access |
| Time | `java.time` | avoid `Date`, `Calendar` |

## Detail

### Naming and layout

A `List<String>` field marked `static final` is not a constant by the constants rule (5.2.4) unless the list itself is unmodifiable and its elements are immutable.

Word choice follows normal English capitalization of acronyms, not all-caps runs (5.3): `loadHttpUrl`, not `loadHTTPURL`. This keeps names readable at a glance and consistent whether the acronym starts, ends, or sits in the middle of the identifier.

When a package name would clash with a keyword or need multiple words, keep it a single lowercase run (5.2.1). One top-level class per file (3.4.1) keeps `grep` and IDE navigation predictable.

### Language use

`@Override` on every override (6.1) turns a typo'd method signature into a compile error instead of a silently unused method that never gets called. A caught exception with an empty body hides a real failure from whoever reads the log later; when there's truly nothing to do, say why:

```java
try {
    optionalCleanup();
} catch (IOException e) {
    // best-effort cleanup; a failure here is not fatal to the caller
}
```

An old-style `switch` that falls through on purpose needs a comment saying so, since an accidental fall-through and an intentional one look identical to a reader (4.8.4):

```java
switch (level) {
    case ERROR:
        alert(message);
        // fall through
    case WARN:
        log(message);
        break;
    default:
        break;
}
```

Javadoc is required on every public or protected class and member, starting with a summary fragment, not a full sentence: `Parses a duration string.`, not `This method parses a duration string.` Skip it on overrides (the interface or superclass already documents the contract) and on members whose name says everything a reader needs (7).

### Types and API design

Records replace hand-written immutable data carriers. A compact constructor validates invariants once, at construction, instead of scattering checks across every call site that builds one:

```java
public record Range(int lo, int hi) {
    public Range {
        if (lo > hi) {
            throw new IllegalArgumentException("lo > hi: " + lo + " > " + hi);
        }
    }
}
```

Sealed interfaces close a hierarchy so the compiler enforces exhaustiveness. Combined with record patterns and pattern-matching `switch` (JEP 440, JEP 441), a `switch` with no `default` branch fails to compile when a new subtype is added, which turns a missed case into a build error instead of a runtime surprise:

```java
sealed interface Shape permits Circle, Rectangle {}
record Circle(double radius) implements Shape {}
record Rectangle(double w, double h) implements Shape {}

double area(Shape s) {
    return switch (s) {
        case Circle c -> Math.PI * c.radius() * c.radius();
        case Rectangle r -> r.w() * r.h();
    };
}
```

`Optional` documents "this method may have nothing to return" at the API boundary. It is not a general substitute for null-checking: a field typed `Optional<String>` still needs a null check for the field itself, and an `Optional` parameter forces every caller to wrap a value that might already be non-null. Use it only as a return type.

Favor composition over inheritance, and mark classes `final` unless they were designed with extension in mind: an unsealed, non-final class with public methods invites subclasses that break invariants the base class assumed no one would touch. When a constructor would need more than a handful of optional parameters, use a builder instead of a wall of overloads.

`equals` and `hashCode` are defined together or not at all; prefer a record over a hand-written pair, since the compiler generates both consistently from the same field list.

Behavior belongs on the type whose data it operates on. A static helper that takes the object as its first argument reads like a language with no methods; an instance method, or `Comparable`, `toString()`, or a static factory on the type itself, keeps the operation next to the data it needs:

```java
// bad: static helper, object passed in as the first argument
class UserUtils {
    static String formatName(User user) {
        return user.lastName() + ", " + user.firstName();
    }
}

// good: the type formats itself
record User(String firstName, String lastName) {
    String formatName() {
        return lastName + ", " + firstName;
    }
}
```

A bare `String`, `int`, or `long` standing in for an ID, a unit, or a sum of money lets a caller pass any string or number in the right position, whether or not it means what the parameter name says. A record wraps the primitive in a type that can validate an invariant in its compact constructor when it has one, so an invalid value never becomes an instance:

```java
// bad: same-typed ids and an amount, easy to mix up at a call site
void transfer(long fromAccountId, long toAccountId, long amountCents) { ... }

// good: each concept is its own validated type
record AccountId(long value) {
    public AccountId {
        if (value <= 0) {
            throw new IllegalArgumentException("account id must be positive: " + value);
        }
    }
}
record Money(BigDecimal amount, Currency currency) {
    public Money {
        if (amount.signum() < 0) {
            throw new IllegalArgumentException("amount must not be negative: " + amount);
        }
    }
}

// from and to still share the AccountId type, so a swap between them still compiles
void transfer(AccountId from, AccountId to, Money amount) { ... }
```

Passing `amount` where `from` or `to` belongs no longer compiles, since `Money` and `AccountId` are different types. Java has no named arguments to catch a `from`/`to` swap the way Kotlin or PHP would, so closing that gap there needs a small parameter record (`record TransferRequest(AccountId from, AccountId to, Money amount)`) built through a named static factory or builder that labels each value as it's supplied.

### Error handling

Checked exceptions signal "the caller can do something about this"; unchecked exceptions signal a programming error the caller isn't expected to recover from. Catching `Exception` broadly to keep a `try` block tidy also catches `NullPointerException` and other bugs, turning a crash a test would have found into a silently swallowed defect. Reserve broad catches for the entry point of a request handler or process, the place that must always produce a response or exit code.

```java
// bad: swallows everything, including bugs
try {
    process(order);
} catch (Exception e) {
    log.warn("processing failed");
}

// good: catch what you can act on, keep the cause
try {
    process(order);
} catch (PaymentDeclinedException e) {
    throw new OrderFailedException("payment declined for order " + order.id(), e);
}
```

`InterruptedException` is the request to stop the thread, and the code further up the stack needs to see it. Catching it and doing nothing leaves the thread's interrupted status cleared, so a later check for cancellation never fires:

```java
try {
    Thread.sleep(delay);
} catch (InterruptedException e) {
    Thread.currentThread().interrupt(); // restore the flag; do not swallow it
    return;
}
```

Try-with-resources closes every `AutoCloseable` even when the body throws, and it reports a suppressed exception from `close()` alongside the original instead of masking it, which a manual `finally` block gets wrong more often than it gets right.

### Concurrency

Virtual threads (JEP 444) make one-thread-per-request the default again: each request gets its own virtual thread and blocks normally on I/O, and a virtual thread that blocks unmounts, leaving its carrier thread free to run other virtual threads. Do not reintroduce the reactive callback style to "save" a virtual thread; that trade only made sense when platform threads were the scarce resource.

```java
try (var executor = Executors.newVirtualThreadPerTaskExecutor()) {
    for (var request : requests) {
        executor.submit(() -> handle(request));
    }
} // executor.close() waits for all submitted tasks
```

Never pool virtual threads: a virtual thread is meant to be created per task and discarded, and pooling them just adds bookkeeping around something already cheap to create. When a workload needs to limit how much load it puts on a downstream resource, do that with a `Semaphore` sized to that resource, not with a small fixed thread pool that limits *thread* count instead of *concurrent calls*.

Pinning matters for blocking code that runs on a virtual thread. Before JDK 24, entering a `synchronized` block and then blocking inside it pins the carrier thread, so the carrier can't run other virtual threads until the block exits; use `ReentrantLock` for any section that blocks for a meaningful time. JDK 24 (JEP 491) removes pinning for most `synchronized` blocks, but blocking inside a native frame (JNI) still pins.

Outside virtual threads, `java.util.concurrent` primitives (`ConcurrentHashMap`, `CompletableFuture`, the executor framework) cover almost everything `wait`/`notify` used to be reached for, with far fewer ways to get the wakeup logic wrong. `CompletableFuture` chains should run on an explicit executor rather than the common pool when the work is CPU-bound or long-running, and every executor you create should be shut down, typically in the same try-with-resources or a shutdown hook.

### Resource handling

Anything that holds a file handle, socket, or database connection should implement `AutoCloseable` and be acquired inside a try-with-resources statement. A resource acquired outside one is a resource leak waiting for an exception path nobody tested:

```java
// bad: leaks the connection on any exception before close()
Connection conn = dataSource.getConnection();
var rows = conn.createStatement().executeQuery(sql);
conn.close();

// good
try (Connection conn = dataSource.getConnection();
     Statement stmt = conn.createStatement();
     ResultSet rows = stmt.executeQuery(sql)) {
    // ...
}
```

### Testing

JUnit 6 (`@Test`, `@ParameterizedTest`) is the default for a new build, with JUnit 5 fine in an existing one; add the project's assertion library, commonly AssertJ, and match whatever it already uses rather than introducing a second assertion style. One behavior per test keeps a failure's name diagnostic: `rejectsNegativeAmount`, not `testValidate3`. Never use `Thread.sleep` to wait for a concurrent effect in a test; poll with a timeout or use the concurrency library's own test utilities (`CountDownLatch`, `CompletableFuture.get(timeout)`), since a sleep either flakes under load or wastes time on every run.

### Performance

Build strings in a loop with `StringBuilder`; repeated `+` concatenation allocates a new `String` on every iteration. Use text blocks for multiline literals instead of concatenated fragments. Logging calls should pass placeholders, not concatenate: `log.info("order={}", orderId)`, not `log.info("order=" + orderId)`, so the string is only built when the log level is enabled.

Streams read well when the transformation is a real pipeline of map/filter/reduce steps; a simple loop that a stream would only obscure should stay a loop. `map` and `filter` lambdas should be free of side effects, since the stream's execution order and whether it runs at all are not guaranteed by the API. `toList()` (Java 16+) returns an unmodifiable list and needs no explicit collector.

### Security pitfalls

SQL and JPQL built by string concatenation are injectable the moment any part of the string comes from user input; `PreparedStatement` binds parameters instead of interpolating them:

```java
// bad
var sql = "SELECT * FROM users WHERE name = '" + name + "'";

// good
try (var stmt = conn.prepareStatement("SELECT * FROM users WHERE name = ?")) {
    stmt.setString(1, name);
    // ...
}
```

`ObjectInputStream.readObject()` on untrusted data lets an attacker construct arbitrary object graphs during deserialization, which is a well-known route to remote code execution; avoid Java's native serialization for anything crossing a trust boundary, and add an allow-list `ObjectInputFilter` when it can't be avoided. XML parsers resolve external entities by default (XXE), which lets a crafted document read local files or make outbound requests; disable external entity resolution on every parser you configure. Use `SecureRandom`, not `Random` or `Math.random()`, for anything security-sensitive such as a token or session ID, since `Random`'s output can be predicted from a few observed values. Build subprocess commands with `ProcessBuilder`'s list-of-arguments constructor rather than a shell string, so a value with `;` or `&&` in it can't inject a second command. `Path.normalize()` collapses `.` and `..` segments but does not follow symlinks, so a symlink inside the path can still point outside the intended root; resolve the path and the root with `toRealPath()` and check `startsWith(base)` on the resolved forms to block traversal.

### Dependencies

The build file, not this document, decides which language level and libraries a module can use; check `Gradle`'s `sourceCompatibility`/toolchain block or Maven's `maven.compiler.release` before assuming a newer language feature is available. Prefer the JDK's own `java.time`, `java.util.concurrent`, and collection factories over a third-party utility library that duplicates them.

### Tooling

Run these through the project's build wrapper inside the dev shell, typically `nix develop --command ./gradlew …` or `nix develop --command ./mvnw …`:

- The formatter the project has configured (google-java-format, usually through Spotless) — run its check task before review, not just its apply task.
- `-Xlint:all -Werror` where the build already turns it on; don't add it ad hoc to a module that doesn't already enable it.

### Default libraries

Jackson 3 is the default JSON library for a new project on Java 17 or newer, while an existing project stays on Jackson 2 rather than mixing major versions in one codebase.

`java.net.http.HttpClient` covers the common HTTP client need without adding a dependency. OkHttp is worth adding only when a project needs something the JDK client doesn't provide, such as connection-pool metrics or interceptors.

SLF4J with Logback is the default logging pair, since `System.out` has no levels or structured output. The Log4j API is itself a facade, not a lock-in risk, so the reason to reach for SLF4J instead is to avoid running a second logging facade alongside it, not to dodge vendor lock-in.

jOOQ or plain JDBC (Spring's `JdbcClient` in a Spring project) is the default for SQL access. A full ORM like Hibernate adds mapping and session-management machinery that plain SQL access doesn't need.

### Anti-patterns

```java
// bad: mutable static state
class Cache {
    static Map<String, User> users = new HashMap<>();
}

// good: instance state, or an immutable, thread-safe shared structure
class Cache {
    private final ConcurrentHashMap<String, User> users = new ConcurrentHashMap<>();
}
```

```java
// bad: Optional as a field
class Config {
    private Optional<String> proxyHost;
}

// good: nullable field, Optional only at the API boundary that reads it
class Config {
    private String proxyHost; // may be null

    Optional<String> proxyHost() {
        return Optional.ofNullable(proxyHost);
    }
}
```

```java
// bad: Date/Calendar arithmetic
Date deadline = new Date(System.currentTimeMillis() + 86400000);

// good: java.time expresses the intent directly
Instant deadline = Instant.now().plus(Duration.ofDays(1));
```

## Review checklist

**Hard violations**
- A caught exception with an empty `catch` block and no comment explaining why.
- `catch (Exception e)` or `catch (Throwable e)` outside the entry point of a request handler or `main`.
- An exception wrapped without keeping the original as the cause.
- `InterruptedException` caught without restoring the interrupt flag.
- A resource that implements `AutoCloseable` acquired outside try-with-resources.
- SQL or JPQL built by string concatenation instead of a `PreparedStatement` with bound parameters.
- `ObjectInputStream.readObject()` on data from outside the process, unless native serialization cannot be avoided and an allow-list `ObjectInputFilter` is set.
- An XML parser configured (or left at its default) with external entities enabled.
- `Random` or `Math.random()` used for a token, session ID, or anything security-sensitive.
- A subprocess command built as a shell string instead of `ProcessBuilder`'s argument list.
- A wildcard import, or a field with an `mName`/`s_name`-style prefix.
- A function that works on one type's data written as a free/static helper instead of a method, where the type is the clear receiver.
- Two parameters or fields of the same primitive type with different meanings (an ID and an amount both `String`), or money represented as `float` or `double` instead of `BigDecimal` or integer minor units.

**Judgment calls**
- Whether a data type should be a record or a hand-written class with mutable fields.
- Whether a hierarchy is actually closed and worth sealing, versus open for real extension.
- Whether `Optional` at a given return site adds clarity or just wraps a value nobody expected to be null.
- Whether a virtual-thread workload's concurrency limit is set against the right downstream resource.
- Whether a stream pipeline is clearer than the loop it replaces.
- Whether a checked exception should exist at all, versus an unchecked one with a clear message.
- Whether a primitive used for an id, a unit, or an amount is worth wrapping in its own type.
- Whether same-role parameters of one type (`from`, `to`) need a struct or parameter object with named fields.
- Whether a dependency other than the Defaults table's pick, for a job the table covers, has a stated reason.

## Sources

- Google Java Style Guide: https://google.github.io/styleguide/javaguide.html
- Oracle, Virtual Threads (Java 21 core libraries guide): https://docs.oracle.com/en/java/javase/21/core/virtual-threads.html
- JEP 395 Records: https://openjdk.org/jeps/395
- JEP 409 Sealed Classes: https://openjdk.org/jeps/409
- JEP 441 Pattern Matching for switch: https://openjdk.org/jeps/441
- JEP 440 Record Patterns: https://openjdk.org/jeps/440
- JEP 444 Virtual Threads: https://openjdk.org/jeps/444
- JEP 491 Synchronize Virtual Threads without Pinning (JDK 24): https://openjdk.org/jeps/491
- OWASP Injection Prevention in Java Cheat Sheet: https://cheatsheetseries.owasp.org/cheatsheets/Injection_Prevention_in_Java_Cheat_Sheet.html
- Jackson, Release 3.0: https://github.com/FasterXML/jackson/wiki/Jackson-Release-3.0
