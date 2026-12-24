# PHP

Target PHP 8.3 or newer for new code. Use an 8.4 feature (property hooks, asymmetric visibility) or an 8.5 feature (the pipe operator) only when the project's `composer.json` `require.php` constraint allows it. The repository's own documented standards and its formatter or linter configuration (PHP-CS-Fixer, PHP_CodeSniffer, PHPStan, or Psalm) win over this file; match the conventions of the surrounding code before reaching for a rule here. `composer.json` decides which language features, and which dependencies, are available.

## Rules

**File and style**
- Layout follows PER Coding Style, and PHP-CS-Fixer's `@PER-CS` set applies it (header order, casing, visibility keywords, trailing commas); the rules here cover what it does not fix.
- `declare(strict_types=1);` in every file.
- No `_` prefix on a property or method name to signal visibility; the `private`/`protected` keyword already says that.
- An attribute goes on its own line above the target it applies to.

**Control flow**
- One blank line before an `if`, `foreach`, `while`, `for`, or `switch`, or before the comment attached to it, unless the statement opens its block or continues the line above (`elseif`/`else`, an assignment, an open bracket, an attribute). A block's closing brace is followed directly by the next plain statement, except the function's final `return`.
- One blank line after a run of local variable assignments, unless the block ends there. One blank line before the function's final `return`, even after a closing brace, unless it is the only statement in the body.
- Use a guard clause and an early `return` instead of nesting the rest of a function inside an `if`.

**Types and language use**
- Type every parameter, return value, and property; use `mixed` only when the value can truly be anything.
- Use strict comparison (`===`, `!==`) and `in_array($x, $arr, true)`; never compare with `==` against user input.
- Use `match` instead of `switch` for a value comparison; `match` compares strictly and throws `UnhandledMatchError` on a missing case instead of silently falling through.
- Use constructor property promotion for a simple data-holding class.
- Use `readonly` on a property that's set once at construction and never changed.
- Use a backed `enum` for a fixed, persisted set of values instead of loose string or int constants.
- Use named arguments when a call's positional arguments would be ambiguous.
- Use the nullsafe operator (`?->`) instead of a chain of `isset`/`??` null checks.
- Avoid an associative array as an ad hoc struct; define a small `readonly` class or DTO instead.
- Put a function that works on a class's data on the class as a method, not a static helper class (`XHelper`) that takes the object as its first argument; use `__toString()` and a named static constructor (`Email::fromString(...)`) instead of a free helper. A static method still fits when there's no clear receiver, or as a named constructor.
- Give an ID, a unit, or an amount of money its own `final readonly class` value object when it crosses a function boundary or could be confused with a same-typed parameter, instead of a bare `string`/`int`/`float`; validate in the constructor only when the type has an invariant to check. Use a value object for money, never a `float`. Never give two parameters of the same primitive type different meanings.
- Mark a class `final` unless it's deliberately designed for extension.

**Errors**
- Throw a specific exception instead of returning `false` or `null` to signal failure.
- Never use `@` to suppress an error; fix the condition or catch the specific exception/warning.
- Keep exceptions specific: catch the narrowest type you can act on, not a blanket `\Throwable`, except at the top of a request handler or CLI entry point.

**Security**
- Use PDO or mysqli with a prepared statement and bound parameters; never build SQL by string interpolation.
- Never call `eval()`, and never call `extract()` on user-controlled data.
- Never call `unserialize()` on untrusted data; use JSON instead.
- Escape output for its context: `htmlspecialchars($s, ENT_QUOTES | ENT_SUBSTITUTE, 'UTF-8')`, or the template engine's autoescape.
- Use `random_bytes()`/`random_int()` for a token or secret, never `rand()`, `mt_rand()`, or `uniqid()`.
- Use `password_hash()`/`password_verify()`; never `md5()` or `sha1()` for a password.
- Use `hash_equals()` to compare a secret (token, HMAC) against user input.
- Avoid shelling out; when unavoidable, use `proc_open()` with an array command, never a concatenated shell string.
- Validate a file path against traversal with `realpath()` and a prefix check against the intended root.
- Validate and filter external input with `filter_var()`; never trust `$_GET`/`$_POST`/`$_COOKIE` directly.

**Tooling and process**
- Commit `composer.lock`; run `composer install` in a deploy, never `composer update`.
- Use PSR-4 autoloading.
- Run the checks the task names. When it names none, run the project's PHPStan or Psalm, its formatter (PHP-CS-Fixer, PHP_CodeSniffer or Pint) and the tests.
- PHP has no build step, so generate at install or deploy time, through a Composer script or the Nix build; never check in `vendor/`, a compiled container or cache (`var/cache`), proxy classes or a generated API client.

### Defaults
Standard library first; the table below names the exceptions where it isn't enough. Last reviewed: 2026-11.

| Job | Default | Alternative or avoid |
|---|---|---|
| Static analysis | PHPStan | Psalm if configured |
| Format | PHP-CS-Fixer (`@PER-CS`) | Laravel Pint in Laravel repos |
| Testing | PHPUnit (current major), Pest | — |
| HTTP client | Symfony HttpClient, Guzzle | avoid raw curl |
| Logging | Monolog | — |
| Money | brick/money | never float |
| Time | `DateTimeImmutable` | Carbon (immutable) in Laravel |
| DB | PDO, Doctrine DBAL | framework ORM where the repo already uses one |
| Refactoring | Rector | — |

## Detail

### Naming and layout

PER Coding Style's header order exists so every file's first few lines are predictable: `<?php`, an optional docblock, `declare(strict_types=1);`, `namespace`, then imports grouped as class, function, const. A linter configured for PER-CS flags a file that deviates from this, so getting it right the first time avoids a churn commit later.

Visibility keywords replace the old convention of a leading underscore for "this is private, don't touch it." `private function _validate()` tells a reader nothing an IDE or linter can enforce; `private function validate()` does the same job through the language itself, and a caller outside the class gets a real error instead of a naming convention to ignore.

### Types and API design

Typing every parameter, return value, and property turns a class of bugs into ones PHPStan or Psalm catches before the code runs, rather than ones that surface as a `TypeError` in production or, worse, a silent coercion. `mixed` is a valid type for a value that's truly arbitrary (a generic cache's stored value, for instance), not a way to avoid deciding what a function actually accepts.

Constructor property promotion removes the boilerplate of declaring a property, then a constructor parameter, then an assignment, for a class whose only job is to hold typed data:

```php
// bad: three places to keep in sync
final class Point
{
    private float $x;
    private float $y;

    public function __construct(float $x, float $y)
    {
        $this->x = $x;
        $this->y = $y;
    }
}

// good
final readonly class Point
{
    public function __construct(
        public float $x,
        public float $y,
    ) {
    }
}
```

`readonly` on a property (PHP 8.1+) or on a whole class (PHP 8.2+) makes an object's immutability part of its type, enforced by the engine: an attempt to reassign the property from outside the constructor throws, instead of relying on a convention that a later change to the class can quietly break.

A backed `enum` replaces a set of loose string or int constants used to represent a fixed domain value (an order status, a currency code). Backing it with a scalar value keeps a stable representation for persistence while the enum case itself is what the rest of the code operates on:

```php
enum OrderStatus: string
{
    case Pending = 'pending';
    case Shipped = 'shipped';
    case Cancelled = 'cancelled';
}
```

`match` differs from `switch` in two ways that matter for correctness, not just style: it compares with `===` instead of `==`, so a case of `0` doesn't accidentally match a case of `false`, and an unmatched value throws `UnhandledMatchError` instead of silently doing nothing, which turns a missed case into a visible error during development instead of a mystery in production.

An associative array standing in for a struct (`['id' => 1, 'name' => 'Alice', 'active' => true]`) has no type checking on its keys, so a typo in a key name fails silently at the point of use instead of at the point of creation. A small `readonly` class with typed, named properties catches that typo as a constructor argument error instead:

```php
// bad
function createUser(array $data): void
{
    // $data['naem'] silently returns null, no error
}

// good
final readonly class NewUser
{
    public function __construct(
        public string $name,
        public string $email,
    ) {
    }
}
```

Behavior belongs on the class whose data it works with. A static helper class that takes the object as its first argument is the same operation as a method, with an extra class to find and an extra argument to get in the right order:

```php
// bad: static helper class, object passed in as the first argument
final class UserFormatter
{
    public static function formatName(User $user): string
    {
        return "{$user->lastName}, {$user->firstName}";
    }
}

// good: the class formats itself
final readonly class User
{
    public function __construct(
        public string $firstName,
        public string $lastName,
    ) {
    }

    public function formatName(): string
    {
        return "{$this->lastName}, {$this->firstName}";
    }
}
```

A bare `string`, `int`, or `float` used for an ID, a unit, or an amount of money lets a caller pass any value in the right position whether or not it means what the parameter name says. With a `final readonly class` value object, passing an amount where an id belongs fails with a `TypeError` raised by the parameter's type. Validating once in the constructor is a separate step: it keeps an invalid value from being built, so code that receives one can assume it's valid:

```php
// bad: two ids of the same raw type and an amount, easy to mix up at a call site
function transfer(string $fromAccountId, string $toAccountId, int $amountCents): void { ... }

// good: each concept is its own validated type
final readonly class AccountId
{
    public function __construct(public string $value)
    {
        if (!preg_match('/^acc_[a-z0-9]+$/', $value)) {
            throw new \InvalidArgumentException("invalid account id: {$value}");
        }
    }
}

function transfer(AccountId $from, AccountId $to, \Brick\Money\Money $amount): void { ... }
```

`$from` and `$to` still share the `AccountId` type, so nothing stops a caller from swapping them positionally; PHP's named arguments close that gap at the call site: `transfer(to: $recipient, from: $sender, amount: $amount)`.

### Error handling

Returning `false` or `null` to signal failure forces every caller to remember to check for it, and PHP's loose comparison makes that check easy to get wrong (`if ($result)` treats `0`, `'0'`, and `null` alike). Throwing a specific exception makes failure impossible to ignore silently: an uncaught exception stops execution loudly instead of letting a `false` propagate into logic that assumed success.

The `@` error-suppression operator hides a warning or notice instead of fixing what caused it, and it suppresses errors from the entire expression it's attached to, not just the one you expected. Catch the specific exception or check the specific condition that could fail instead:

```php
// bad
$contents = @file_get_contents($path);

// good
if (!is_readable($path)) {
    throw new FileNotReadableException("cannot read file: {$path}");
}
$contents = file_get_contents($path);
if ($contents === false) {
    throw new FileNotReadableException("cannot read file: {$path}");
}
```

Catch the narrowest exception type a `catch` block can actually act on. A blanket `catch (\Throwable $e)` at a function's call site hides a programming error (a `TypeError`, an `ArgumentCountError`) behind the same handling as an expected, recoverable failure; reserve a broad catch for the top of a request dispatcher or CLI entry point, the place that must always return a response or exit with a status.

### Request lifecycle and long-running processes

A traditional PHP request starts with a clean process state and ends when the response is sent, so a static property, a global, or anything cached in memory between requests only persists within that one request under FPM's typical configuration (each worker handles one request at a time, and workers are recycled). Code that assumes in-memory state survives across requests (an in-process cache, a counter) needs a real store (APCu, Redis, the database) instead.

A long-running worker (a queue consumer, a CLI daemon under something like ReactPHP or Swoole, or a plain `while (true)` loop) breaks that assumption: a static property or a value held in a long-lived object now persists across many units of work, so a leftover reference, an unclosed database connection, or a growing array accumulates for the life of the process instead of being cleaned up by the request boundary. Explicitly reset or close anything request-scoped at the end of each unit of work in a long-running process, and watch memory growth in a way a short request never needed to.

### Resource handling

A file handle, database connection, or cURL handle acquired inside a function should be closed in a `finally` block, or by a wrapper that closes it automatically, so an exception partway through doesn't leak it:

```php
$handle = fopen($path, 'rb');
try {
    return stream_get_contents($handle);
} finally {
    fclose($handle);
}
```

`DateTimeImmutable` avoids a class of bugs `DateTime` invites: every mutator method on `DateTime` (`modify()`, `add()`, `sub()`) changes the object in place and also returns it, so a call like `$date->modify('+1 day')` that a reader expects to return a new date actually mutates the original too. `DateTimeImmutable`'s equivalent methods return a new instance and leave the original untouched, matching what most callers actually expect.

### Testing

PHPUnit or Pest, whichever the project already uses, cover most needs; match the existing choice rather than introducing a second one. Name a test for the behavior it checks (`rejects_negative_amount`, marked `#[Test]` or prefixed `test`), and keep a test to one behavior so a failure's name says what broke. Mock or fake an external dependency (HTTP client, filesystem, clock) rather than hitting a real network or filesystem in a unit test; reserve real I/O for an integration test that's explicitly marked as one.

### Performance

OPcache should be on in production; it caches compiled bytecode across requests, avoiding a full parse-and-compile on every one. `mb_*` string functions handle multibyte UTF-8 correctly where the plain `str_*` functions operate byte by byte and can split a multibyte character in the middle; use `mb_strlen`, `mb_substr`, and the rest wherever the string might contain non-ASCII text, which in practice is most user-facing text.

### Security pitfalls

SQL built by string interpolation is injectable the moment any part of it comes from user input. A prepared statement with bound parameters separates the query structure from the data, so a value like `' OR '1'='1` is bound as a literal string, not parsed as SQL:

```php
// bad
$result = $pdo->query("SELECT * FROM users WHERE email = '{$email}'");

// good
$stmt = $pdo->prepare('SELECT * FROM users WHERE email = :email');
$stmt->execute(['email' => $email]);
```

`unserialize()` on data that can originate outside the process lets an attacker construct arbitrary object graphs, including instances of classes with a `__wakeup()` or `__destruct()` that does something dangerous; this is a well-documented route to remote code execution in PHP applications. Use `json_decode()` for any data crossing a trust boundary instead.

`extract()` on an array built from user input creates a variable for every key in that array, which can silently overwrite an existing variable in scope, including one used for an authorization check earlier in the same function. Avoid `extract()` on anything that isn't a fixed, known set of keys the code controls.

Output escaping depends on where the output lands: `htmlspecialchars($s, ENT_QUOTES | ENT_SUBSTITUTE, 'UTF-8')` for HTML body or attribute context, a URL-encoding function for a query string, and the template engine's own autoescape (Twig, Blade) when one is in use, since bypassing autoescape with a raw/unescaped print defeats the protection the template engine is there to provide.

`rand()` and `mt_rand()` are not cryptographically secure, and `uniqid()` is time-based and guessable; a session token, password reset token, or API key needs `random_bytes()` or `random_int()`, backed by the operating system's CSPRNG. Comparing a secret against user input with `===` leaks timing information an attacker can use to guess the secret byte by byte; `hash_equals()` compares in constant time regardless of where the strings first differ.

A file path built from a user-supplied filename is a traversal risk if it isn't checked; `realpath()` resolves `../` segments and symlinks, and comparing the result against the intended base directory catches an attempt to escape it. `$baseDir` must itself be the result of `realpath()`, or the prefix check compares unresolved and resolved paths:

```php
$resolved = realpath($baseDir . '/' . $userSuppliedName);
if ($resolved === false || !str_starts_with($resolved, $baseDir . DIRECTORY_SEPARATOR)) {
    throw new \RuntimeException('invalid path');
}
```

A file upload needs the same treatment as any other untrusted input: validate the MIME type server-side (the client-supplied `Content-Type` is not trustworthy), store the file outside the webroot or somewhere it can't be executed, and give it a random generated name rather than the name the client sent, which prevents both an overwrite of an existing file and an attempt to plant a script with an executable extension.

Session configuration matters as much as session code: `session.cookie_httponly=1` and `session.cookie_secure=1` keep the session cookie away from client-side script and off plain HTTP, `session.cookie_samesite=Strict` (or `Lax` where cross-site linking needs to work) limits cross-site request use of the cookie, and `session.use_strict_mode=1` rejects an uninitialized session ID instead of adopting it. Call `session_regenerate_id(true)` right after a successful login, so a session ID an attacker fixed before authentication can't be reused afterward.

### Dependencies

`composer update` in a deploy would resolve against the current state of the package registry instead of the locked versions and can introduce an untested change at deploy time.

### Tooling

Run these through Composer inside the dev shell, typically `nix develop --command composer …`:

- The project's static analyzer (PHPStan or Psalm), at whatever level the project has configured — run it as a hard check, not an advisory one.
- PHP-CS-Fixer, PHP_CodeSniffer or Pint with the project's PER-CS ruleset — run the check/dry-run mode before review, the fix mode to apply it.

### Default libraries

PHPStan is the default static analyzer; Psalm stays fine in a project that already uses it, since switching analyzers mid-project usually costs more in re-baselining than it gains.

brick/money models an amount as an arbitrary-precision decimal (`BigDecimal`) instead of a float, so a sum of cents doesn't pick up the rounding errors a `float` introduces after repeated arithmetic. Use it, or a project's own value object built the same way, instead of a bare `float` for anything financial.

`DateTimeImmutable` is the default date and time type; the immutable Carbon variant stays the default in a Laravel project, since Laravel's own APIs already return and accept it.

Symfony HttpClient or Guzzle, typed against PSR-18, are the default HTTP clients; raw `curl` skips the timeout, retry, and error handling both libraries already provide.

### Anti-patterns

```php
// bad: loose comparison against user input
if ($_GET['id'] == $expectedId) { ... }

// good: validate first, handle failure, then compare strictly
$id = filter_input(INPUT_GET, 'id', FILTER_VALIDATE_INT);
if ($id === false || $id === null) {
    throw new InvalidRequestException('id must be an integer');
}
if ($id === $expectedId) { ... }
```

```php
// bad: exception type too broad, hides programming errors
try {
    $service->process($order);
} catch (\Throwable $e) {
    logError($e);
}

// good: catch what you expect, let a programming error surface
try {
    $service->process($order);
} catch (PaymentDeclinedException $e) {
    logPaymentFailure($order, $e);
}
```

## Review checklist

**Hard violations**
- A file missing `declare(strict_types=1);`.
- SQL built by string interpolation instead of a prepared statement with bound parameters.
- `unserialize()` called on data that can originate outside the process.
- `@` used to suppress an error instead of fixing or catching the actual condition.
- `==`/`!=` used to compare against user-controlled input, or `in_array()` called without the strict third argument where the values could collide loosely.
- `rand()`, `mt_rand()`, or `uniqid()` used for a token, password reset code, or anything security-sensitive.
- A secret compared with `===`/`!==` instead of `hash_equals()`.
- `extract()` called on an array built from user input.
- A missing visibility keyword on a property, method, or class constant.
- `composer update` run as part of a deploy instead of `composer install`.
- A function that works on one type's data written as a free/static helper instead of a method.
- Two same-typed parameters or fields with different meanings that could be swapped at a call site, or money represented as a `float`.

**Judgment calls**
- Whether an associative array is really an ad hoc structure or should become a typed DTO.
- Whether a class should be `final` or is actually designed for extension.
- Whether a broad `catch` sits at a real top-level boundary or is hiding a bug.
- Whether a long-running worker resets enough request-scoped state between units of work.
- Whether `mixed` on a given parameter reflects real flexibility or an unfinished type.
- Whether a PHPStan/Psalm baseline suppression is masking a real issue or a false positive worth documenting.
- Whether a primitive used for an id, a unit, or an amount deserves its own value object.
- Whether a dependency other than the Defaults table's pick, for a job the table covers, has a stated reason.

## Sources

- PER Coding Style 3.x: https://www.php-fig.org/per/coding-style/
- PSR-4 autoloading: https://www.php-fig.org/psr/psr-4/
- PHP The Right Way: https://phptherightway.com/
- OWASP PHP Configuration Cheat Sheet: https://cheatsheetseries.owasp.org/cheatsheets/PHP_Configuration_Cheat_Sheet.html
- PHP manual, type declarations: https://www.php.net/manual/en/language.types.declarations.php
- PHP manual, enumerations: https://www.php.net/manual/en/language.enumerations.php
- PHP manual, readonly properties: https://www.php.net/manual/en/language.oop5.properties.php#language.oop5.properties.readonly-properties
- OWASP SQL Injection Prevention Cheat Sheet: https://cheatsheetseries.owasp.org/cheatsheets/SQL_Injection_Prevention_Cheat_Sheet.html
- Pest, PHPStan: https://pestphp.com/docs/phpstan
- brick/money: https://github.com/brick/money
