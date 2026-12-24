# Kotlin

Target Kotlin 2.x (the K2 compiler) for new code. The repository's own documented standards and its formatter or linter configuration (ktlint, detekt) win over this file; match the conventions of the surrounding code before reaching for a rule here. The build file (Gradle) decides which language version, compiler flags, and dependencies (including `kotlinx.serialization` or another library for the same job) are available.

## Rules

**Files and naming**
- Name a file after its single class when it holds one; give a multi-declaration file a descriptive UpperCamelCase name, never `Util.kt`.
- Packages lowercase, no underscores; classes UpperCamelCase; functions, properties, and locals lowerCamelCase.
- `const val` and top-level or object `val`s holding deeply immutable data use SCREAMING_SNAKE_CASE; everything else uses lowerCamelCase even when it's a `val`.
- Back a public read-only property with a private mutable one named with a leading underscore (`_items` backing `items`).
- Treat acronyms as words in a name: `IOStream` (short, both letters capitalized), `XmlFormatter` (longer, only the first letter capitalized).
- Avoid `Manager` and `Wrapper` as a type's whole reason for existing; name it for what it does.
- `sort` mutates the receiver; `sorted` returns a copy. Don't blur that distinction with a custom name.

**Layout**
- Order a class body as: properties and init blocks, secondary constructors, methods, companion object last.
- Group related declarations together; don't sort members by visibility or alphabetically. Keep overloads adjacent.

**Control flow**
- One blank line before an `if`, `for`, `while`, or `when`, or before the comment attached to it, unless the statement opens its block or continues the line above (`else`, a `when` branch, an assignment, an open bracket, an annotation). A block's closing brace is followed directly by the next plain statement, except the function's final `return`.
- One blank line after a run of `val` or `var` declarations, unless the block ends there. One blank line before the function's final `return`, even after a closing brace, unless it is the only statement in the body.
- Use a guard clause with an early `return` instead of nesting the rest of a function inside an `if`.

**Language use**
- Default to `val`; reach for `var` only when reassignment is the point.
- Type public signatures with the read-only collection interfaces (`List`, `Map`, `Set`), not `ArrayList` or `HashMap`.
- Prefer a default parameter value over a family of overloads.
- Give a single-expression function an expression body; omit an explicit `: Unit` return type.
- Use `if`, `when`, and `try` as expressions where that reads better than an imperative assignment.
- Use `if` for a binary choice, `when` for three or more branches.
- Prefer a higher-order function (`map`, `filter`, `fold`) over a hand-rolled loop for a data transform; prefer a plain `for` loop over `forEach` unless the receiver is nullable or it ends a call chain.
- Use `0..<n` for a half-open range instead of `0 until n`.
- Use string templates instead of concatenation; use raw strings with `trimIndent()` or `trimMargin()` for multiline text.
- Introduce a `typealias` for a functional or generic type that repeats across signatures.
- Use `it` only in a short, non-nested lambda; never rely on more than one labeled `return` inside a chain of lambdas.
- Use named arguments when several parameters share a type, or for any `Boolean` argument at a call site.
- Pick one scope function (`let`, `run`, `apply`, `also`, `with`) per job by its receiver and return value; don't nest scope functions or chain them where a local `val` would read more clearly.
- Declare an explicit Kotlin type at every public boundary that receives a platform type from Java.

**Null safety**
- Never use `!!` outside a proven invariant; use `requireNotNull(x) { "why" }`, `checkNotNull`, or `?:` with an early return instead.
- Use `lateinit` only for a field a framework injects or a test fixture set up in `@BeforeEach`, never as a way to defer null-checking.
- Use `require()` for an argument check, `check()` for a state check, `error()` for an unreachable branch.

**Types**
- Model a closed set of states with a sealed interface or class and an exhaustive `when` with no `else` branch.
- Use `data class` for a value type internal to the app.
- Avoid `data class` in a published public API; its generated `componentN` and `copy` lock the property list into binary compatibility.
- Keep a published class `final` (Kotlin's default) or `sealed`; open it only when it's designed for extension.
- Avoid a bare `Boolean` parameter in a public function; use an enum or a sealed type that names the choice.
- Put a function that works on a type's data as a member function, or an extension function declared next to the type, instead of a top-level `XUtils` helper taking the type as its first parameter. Construct through a companion `fun parse`/`fun of` or `operator fun invoke`; override `toString` when the textual form is part of the domain.
- Give an ID, a unit, a money amount, or another domain value its own `@JvmInline value class` (`UserId(val value: String)`) when it crosses a function boundary or could be confused with a same-typed parameter, instead of passing the bare primitive around; add an `init { require(...) }` block only when the type has an invariant to check. Never give two parameters of the same primitive type different meanings. Money is never a `Float` or `Double`: integer minor units or `BigDecimal`.

**Coroutines**
- Inject a `CoroutineDispatcher` into a class instead of hard-coding `Dispatchers.IO` inside it.
- Move blocking work inside a suspend function to `withContext(ioDispatcher)`; a suspend function must never block the thread that calls it.
- Expose `suspend` functions for one-shot work and `Flow` for a stream; expose `StateFlow`/`Flow`, never the mutable backing type.
- Launch scoped work with `coroutineScope` or `supervisorScope`; give work that must outlive its caller an injected external `CoroutineScope`. Never use `GlobalScope`.
- Check `ensureActive()` or call `yield()` inside a CPU-bound or blocking loop so cancellation stays cooperative.
- Catch specific exception types; never swallow `CancellationException`, rethrow it, and remember `runCatching` inside suspend code catches it too unless you rethrow.
- Test coroutine code with `runTest` and a single shared `TestDispatcher` scheduler.

**Security**
- Bind SQL parameters; never build a query with string templates or concatenation.
- Build a subprocess command as an argument list (`ProcessBuilder`), never a shell string.
- Use `SecureRandom` for tokens, never `kotlin.random.Random`.
- Never deserialize untrusted data with Java serialization, and disable external entity resolution on every XML parser.

**Build**
- Generate code with KSP (kapt only where a processor has no KSP version) or a Gradle plugin into `build/generated`, never under `src/`.
- Run the checks the task names. When it names none, run the project's `ktlintCheck` or `detekt` task and `./gradlew test`.

### Defaults
Standard library first; the table below names the exceptions where it isn't enough. Last reviewed: 2026-11.

| Job | Default | Alternative or avoid |
|---|---|---|
| Serialization | `kotlinx.serialization` | Jackson in Spring projects |
| HTTP client/server | Ktor | OkHttp on Android |
| Async | `kotlinx.coroutines` | avoid RxJava in new code |
| Time | `kotlin.time` Instant/Clock/Duration; `kotlinx-datetime` for `LocalDate`/`LocalDateTime`/time zones | avoid `java.util.Date` |
| Testing | JUnit 5/6, Kotest, MockK, Turbine | avoid Mockito |
| SQL | Exposed | SQLDelight for multiplatform |
| CLI | Clikt | — |

## Detail

### Naming and layout

A file that declares one class takes that class's name; a file with several top-level functions or properties takes a descriptive name that says what they're for, not `Util.kt` or `Helpers.kt`, which say nothing about the contents six months later. A multiplatform source set adds a platform suffix (`Platform.jvm.kt`, `Platform.ios.kt`) to the shared name.

Class layout groups by role, not alphabetically and not by visibility: properties and `init` blocks first, then secondary constructors, then methods, with the companion object last. A reader scanning top to bottom sees the class's state before its behavior. Keep overloaded functions next to each other so a reader comparing them doesn't have to scroll.

Casing marks a constant: `const val MAX_RETRIES = 3` is SCREAMING_SNAKE_CASE because it's inlined at compile time and its value can never change without recompiling callers. A top-level or object `val` with no custom getter that holds deeply immutable data follows it; any other `val`, such as a local or one holding mutable data, stays lowerCamelCase. Kotlin keeps a two-letter acronym uppercase and capitalizes only the first letter of a longer one: `IOStream`, not `IoStream` or `IOSTREAM`; `XmlFormatter`, not `XMLFormatter`.

### Language use

A default parameter value replaces a family of overloads that all funnel into one implementation, and it documents the common case at the call site instead of forcing a reader to guess which overload is the "real" one:

```kotlin
// bad: three overloads, one real implementation
fun connect(host: String) = connect(host, 443)
fun connect(host: String, port: Int) = connect(host, port, timeoutMs = 5000)
fun connect(host: String, port: Int, timeoutMs: Int) { ... }

// good
fun connect(host: String, port: Int = 443, timeoutMs: Int = 5000) { ... }
```

Named arguments earn their keep at a call site with several parameters of the same type, or with any `Boolean`, where a positional call reads as a guess: `createUser("Alice", true, false)` doesn't say what the booleans mean; `createUser("Alice", isAdmin = true, sendWelcomeEmail = false)` does.

Scope functions each answer a different question, and picking the wrong one for the job is a common source of confusing code: `let` and `run` return the lambda's result and take the receiver as `it` or `this` respectively; `also` and `apply` return the receiver itself and are for side effects; `with` is `run` called non-fluently on an existing reference. Nesting them, or chaining several to avoid naming an intermediate value, usually reads worse than a couple of local `val`s:

```kotlin
// bad: nested scope functions, hard to tell what "it" refers to at each level
user?.let { u -> u.address?.let { a -> a.city?.let { c -> render(c) } } }

// good: early returns, one name per value
val address = user?.address ?: return
val city = address.city ?: return
render(city)
```

`0..<n` says "up to but not including n" directly; `0 until n` says the same thing through a named function that a reader has to know maps to a half-open range. Both compile to the same range check, so this is a readability choice, not a performance one.

### Types and API design

A function that reads or changes a type's data belongs on that type, as a member function, or as an extension function declared next to the type, instead of a top-level helper that takes the type as its first argument. A `UserUtils.kt` full of functions like `UserUtils.fullName(user)` is a step removed from `user.fullName()`, and it doesn't show up in the type's own autocomplete:

```kotlin
// bad: free helper in a Utils file, not discoverable from User
object UserUtils {
    fun fullName(user: User): String = "${user.first} ${user.last}"
}

// good: extension function declared next to User
fun User.fullName(): String = "$first $last"
```

Sealed classes and interfaces turn a closed set of states into something the compiler checks. A `when` with no `else` branch fails to compile when a new subtype is added, catching a missed case at build time:

```kotlin
sealed interface LoadState {
    data object Loading : LoadState
    data class Loaded(val data: String) : LoadState
    data class Failed(val error: Throwable) : LoadState
}

fun render(state: LoadState) = when (state) {
    LoadState.Loading -> showSpinner()
    is LoadState.Loaded -> showData(state.data)
    is LoadState.Failed -> showError(state.error)
}
```

A `value class` wraps a primitive with no runtime allocation in most cases, turning a bug class ("passed a customer ID where an order ID belonged") into a type error instead of a production incident:

```kotlin
@JvmInline
value class CustomerId(val value: String)

@JvmInline
value class OrderId(val value: String)

fun findOrders(customerId: CustomerId): List<OrderId> = ...
```

Validating in the constructor keeps a `value class` instance from ever being invalid:

```kotlin
// bad: no validation, any string becomes a "valid" email
@JvmInline
value class EmailAddress(val value: String)

// good: validated once at construction
@JvmInline
value class EmailAddress(val value: String) {
    init {
        require(value.contains("@")) { "not an email address: $value" }
    }
}
```

A published library's public API avoids `data class`: its compiler-generated `componentN()` functions and `copy()` fix the property list and order into the binary contract, so adding a property later is a breaking change for any caller destructuring the type. Keep classes `final` by default, matching Kotlin's own default, and open a class only when it's designed and documented for subclassing. Explicit API mode (`explicitApi()` in a library module's Gradle config) forces every public declaration to state its visibility and return type, which keeps inferred types from silently becoming part of the public contract.

A boolean parameter reads fine in the declaration and unreadable at the call site: `resize(width, height, true)` doesn't say what `true` means without checking the signature. An enum or a sealed type names the choice at the call site too:

```kotlin
// bad
fun resize(width: Int, height: Int, preserveAspect: Boolean)

// good
enum class AspectRatio { Preserve, Stretch }
fun resize(width: Int, height: Int, aspect: AspectRatio)
```

A public function taking a `List<T>` or `Map<K, V>` accepts any concrete collection a caller has, including an immutable one; typing the same parameter as `ArrayList<T>` or `MutableList<T>` forces every caller to have (or build) a mutable collection just to satisfy the signature, even when the function never mutates it. Read-only interfaces in a public signature keep the function honest about whether it mutates its input.

### Error handling

`require()`, `check()`, and `error()` map to the exception a caller should expect: `require()` throws `IllegalArgumentException` for a bad argument, `check()` throws `IllegalStateException` for an object used in the wrong state, `error()` throws `IllegalStateException` for a branch that should be unreachable. Each takes a lazy message so the string is only built when the check actually fails:

```kotlin
@JvmInline
value class Cents(val value: Long)

class Account(private var balance: Cents) {
    fun withdraw(amount: Cents) {
        require(amount.value > 0) { "amount must be positive, was ${amount.value}" }
        check(balance.value >= amount.value) { "insufficient balance: ${balance.value} < ${amount.value}" }
        balance = Cents(balance.value - amount.value)
    }
}
```

`!!` converts a nullable type to non-null by throwing if it's actually null, with no message saying why the value was expected to be present. `requireNotNull(x) { "why" }` and `checkNotNull(x) { "why" }` do the same conversion with a message that helps whoever reads the crash. Reserve `!!` for a case backed by a real, provable invariant, and even then prefer naming the invariant with `checkNotNull`.

`Result<T>` from the standard library is a fine tool for a function whose caller wants to inspect success and failure without unwinding the stack, but it isn't a substitute for a project's own domain-error type; don't introduce it as the return type for a public API unless the project already uses that pattern.

### Concurrency

Coroutines separate "what dispatcher runs this" from "what this code does." A class that hard-codes `Dispatchers.IO` inside a suspend function can't be tested with a fake dispatcher and can't be moved to a different one later without touching every call site; inject the dispatcher instead:

```kotlin
class UserRepository(private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO) {
    suspend fun loadUser(id: String): User = withContext(ioDispatcher) {
        database.queryUser(id) // blocking call, safely off the caller's dispatcher
    }
}
```

Exposing the read-only `StateFlow`/`Flow` type instead of the mutable backing type lets a consumer observe state but not overwrite it.

`coroutineScope` and `supervisorScope` bound a block of concurrent work to the lifetime of that block: every child finishes or the scope propagates the failure (or, for `supervisorScope`, isolates it) before the block returns. Work that must keep running after its launching function returns needs an external `CoroutineScope` injected into the class, tied to a lifecycle the caller controls. `GlobalScope` ties work to the whole process lifetime with no way to cancel it from the place that started it, so its use is effectively always a bug.

Cancellation in coroutines is cooperative: a suspend function only notices a cancellation request at a suspension point. A tight CPU-bound loop or a `while` loop around blocking calls needs an explicit `ensureActive()` or `yield()` so it actually stops when cancelled, instead of running to completion regardless.

`CancellationException` is how a coroutine's cancellation propagates up its call chain. Catching a broad exception type and not rethrowing `CancellationException` breaks cancellation for the whole scope; `runCatching` is a common way to do this by accident, since it wraps a thrown `CancellationException` into a `Result.failure` instead of letting it propagate:

```kotlin
// bad: swallows cancellation
val result = runCatching { fetchData() }

// good: let CancellationException propagate
try {
    fetchData()
} catch (e: CancellationException) {
    throw e
} catch (e: IOException) {
    // handle a real failure
}
```

### Resource handling

`use { }` closes a `Closeable` deterministically, the Kotlin equivalent of Java's try-with-resources, and should wrap any file, socket, or database handle a function acquires. Coroutine code that acquires a resource inside a suspend function should still release it with `use` or a `finally` block that runs even when the coroutine is cancelled mid-suspension.

### Testing

`runTest` runs suspend test code on a `TestCoroutineScheduler`, advancing virtual time instead of waiting on real delays, so a test with a `delay(5.seconds)` in it still runs instantly. Share one scheduler across the dispatchers a test injects (`StandardTestDispatcher(testScheduler)` for code that should run in dispatched order, `UnconfinedTestDispatcher(testScheduler)` for code that should run eagerly) so both stay in sync with the same virtual clock.

### Performance

`sorted`, `filter`, and `map` on a `List` each allocate a new list; a chain of several of them over a large collection allocates once per step. A `Sequence` (`asSequence()`) evaluates lazily, element by element, which matters for a long chain over a large source but adds overhead for a short one, so reach for it when profiling shows the allocation matters, not by default.

An inline function with a lambda parameter (`inline fun <T> measure(block: () -> T): T`) avoids allocating a `Function0` object and a call-site closure for the lambda, which matters in a hot path called many times per second; it costs code size at each call site, since the compiler copies the function body in, so reserve `inline` for small, frequently called functions rather than applying it everywhere a lambda parameter appears.

### Security pitfalls

Kotlin runs on the JVM and inherits its pitfalls: build SQL through a parameterized API (Exposed's typed query builder, or `PreparedStatement` when using JDBC directly), never through string interpolation of user input. Avoid Java's native object serialization for untrusted data, and disable external entity resolution on any XML parser Kotlin code configures. Use `SecureRandom` for a token or session ID; `Random.Default` is fine for non-security randomness only, since it's predictable enough for an attacker to guess.

### Tooling

Run these through the project's Gradle wrapper inside the dev shell, typically `nix develop --command ./gradlew …`:

- `ktlintCheck` or `detekt` — whichever the project has configured; run its check task, not just its format/autocorrect task, before review.
- `./gradlew test` — unit and coroutine tests, including any `runTest`-based suites.

### Default libraries

`kotlin.time.Instant`, `Clock`, and `Duration` live in the standard library, so code that only needs an instant or a duration needs no extra dependency. `Instant` and `Clock` are stable since Kotlin 2.3; from 2.1.20 until then they are experimental and need `@OptIn(ExperimentalTime::class)`. `kotlinx-datetime` (still experimental, 0.8.x) adds `LocalDate`, `LocalDateTime`, and time zone support the stdlib doesn't cover; reach for it only when a type needs a calendar date or a zone, not for a bare instant or duration.

MockK is the default for mocking because it can mock a final class, and a top-level or extension function, without the proxy-based workarounds Mockito needs for Kotlin's default-final classes. Turbine adds assertions for testing a `Flow` without a hand-rolled collection loop.

`kotlinx.serialization` is the default for serialization outside a Spring project; a Spring project's existing Jackson integration across its HTTP and messaging support makes Jackson the more natural fit there.

Ktor is the default HTTP client and server; OkHttp remains the common choice on Android because of its existing tooling and interceptor ecosystem there.

### Anti-patterns

```kotlin
// bad: type wraps nothing but its own purpose; name says "what kind of class" not "what it is"
class UserManager {
    fun save(user: User) { ... }
    fun delete(id: String) { ... }
}

// good: name the responsibility
class UserRepository {
    fun save(user: User) { ... }
    fun delete(id: String) { ... }
}
```

```kotlin
// bad: exposes the mutable backing flow
class Counter {
    val count = MutableStateFlow(0)
}

// good: read-only outside, mutable only inside
class Counter {
    private val _count = MutableStateFlow(0)
    val count: StateFlow<Int> = _count
}
```

```kotlin
// bad: !! with no invariant, no message
val user = repository.findUser(id)!!

// good: name the invariant
val user = checkNotNull(repository.findUser(id)) { "user $id must exist at this point" }
```

## Review checklist

**Hard violations**
- `!!` with no proven invariant.
- `CancellationException` caught and not rethrown, including through an unguarded `runCatching` in suspend code.
- A dispatcher (`Dispatchers.IO` or any other) hard-coded inside a class body; a constructor default such as `ioDispatcher: CoroutineDispatcher = Dispatchers.IO` is the injected form.
- `GlobalScope` used at all.
- A `MutableStateFlow` or other mutable state holder exposed as a public property instead of its read-only interface.
- A `when` over a sealed type with an `else` branch that would hide a missing case.
- SQL built by string interpolation instead of a parameterized query.
- A public library API exposing a `data class` whose `copy()`/`componentN()` become part of the binary contract.
- A function that works on one type's data written as a top-level helper instead of a member or extension function.
- Two same-typed parameters or properties with different meanings that could be swapped at a call site, or money represented as `Float` or `Double`.

**Judgment calls**
- Whether a `Sequence` is worth its lazy-evaluation overhead for a given chain and collection size.
- Whether a scope function chain is clearer than an equivalent local `val`.
- Whether a `Boolean` parameter should become an enum or a sealed type.
- Whether `Result<T>` fits the project's existing error-handling style or introduces a second one.
- Whether a primitive used for an id, a unit, or an amount deserves its own `value class`, weighed against the boxing that generics or a nullable type would force onto it.
- Whether a coroutine's cancellation checks (`ensureActive()`/`yield()`) are placed often enough in a long-running loop.
- Whether a dependency other than the Defaults table's pick, for a job the table covers, has a stated reason.

## Sources

- Kotlin coding conventions: https://kotlinlang.org/docs/coding-conventions.html
- Kotlin library API guidelines: https://kotlinlang.org/docs/api-guidelines-introduction.html
- Android coroutines best practices: https://developer.android.com/kotlin/coroutines/coroutines-best-practices
- Kotlin coroutines exception handling: https://kotlinlang.org/docs/exception-handling.html
- Kotlin coroutines cancellation and timeouts: https://kotlinlang.org/docs/cancellation-and-timeouts.html
- kotlinx-datetime: https://github.com/Kotlin/kotlinx-datetime
- MockK: https://github.com/mockk/mockk
