# Nix

Target a flake-based setup on a current `nixpkgs` release, using `nix` with flakes enabled. The repository's own `.nixfmt.toml`/`treefmt.toml` and the conventions of neighboring files win over anything here; match nearby code first. The flake's `inputs` decide which `nixpkgs` version, and therefore which library functions and module options, are actually available. Home Manager modules follow the same module-system rules as NixOS modules throughout this file.

## Rules

**Evaluation hygiene**
- Never use a top-level `with`; it hides where a name comes from and defeats static analysis. Use `inherit (lib) mkOption types;` or explicit `lib.` prefixes instead.
- Never use an unpinned `<nixpkgs>` lookup path; pin inputs through the flake (or npins for non-flake setups).
- Avoid `rec`; use `let ... in` instead. In `mkDerivation`, prefer the `finalAttrs:` pattern over `rec`.
- Quote every URL string; bare URL literals are deprecated.
- Use `lib.recursiveUpdate` (or let the module system merge) for nested attribute sets; `//` only shallow-merges the top level.
- Call `import nixpkgs { }` with explicit `config = { }; overlays = [ ];`, or use `inputs.nixpkgs.legacyPackages.${system}` in a flake, so evaluation doesn't depend on the caller's ambient Nix configuration.
- Never let a derivation depend on `builtins.fetchurl`/`fetchTarball` without a pinned hash.
- Use `builtins.path { name = ...; path = ./.; }` or `lib.fileset` when a source path's store hash must not depend on the containing directory's name.

**Modules**
- Type every `mkOption` with a specific `type`; avoid `types.anything` and `types.attrs`.
- Give every option a `description`; give it a `default` when one exists, and `defaultText` (via `lib.literalExpression`) when the default references `pkgs` or `config`.
- Use `mkEnableOption "foo"` for boolean toggles and `mkPackageOption pkgs "foo" { }` for package choices, not hand-rolled equivalents.
- Never make `imports` depend on `config`; that is infinite recursion.
- Use `lib.mkIf cfg.enable { ... }` to gate config blocks and `lib.mkMerge` to combine several conditional blocks, rather than `if`/`else` on a whole attribute set.
- Reserve `lib.mkForce` for real overrides; prefer `lib.mkDefault` so downstream configuration can still override the default.
- Add an `assertions` entry for any invalid option combination the type system can't already rule out.
- Type a freeform `settings` option with `pkgs.formats.<fmt> { }` (RFC 42), not string-templated `extraConfig`.

**Secrets and services**
- Never put a secret value in a Nix string; it lands world-readable in `/nix/store`. Reference a runtime path (sops-nix's `config.sops.secrets."x".path`, agenix's `config.age.secrets."x".path`, systemd `LoadCredential`) instead.
- Harden systemd services with `DynamicUser`, `ProtectSystem = "strict"`, `ProtectHome`, `PrivateTmp`, `NoNewPrivileges` and a `CapabilityBoundingSet` scoped to what the service needs; check with `systemd-analyze security`.

**Derivations and scripts**
- Use `writeShellApplication` for scripts that need `runtimeInputs` on `PATH`; it runs ShellCheck at build time and sets `errexit`, `nounset` and `pipefail`. Reach for `writeShellScript`/`writeShellScriptBin` only when those checks are unwanted.
- Prefer `lib.getExe pkg` or `lib.getExe' pkg "name"` over hardcoding `${pkg}/bin/name`; an interpolated path stays acceptable where the surrounding code already uses that style.
- Use `replaceVars`/`replaceVarsWith` for `@var@` substitution; `substituteAll` has been removed from nixpkgs.
- Set `meta.description`, `meta.license` and `meta.mainProgram` on a derivation meant for distribution or reuse; a small internal builder such as `writeShellApplication` or `runCommand` doesn't need `meta.license`.
- Use `lib.optional`, `lib.optionals`, `lib.optionalString` and `lib.optionalAttrs` instead of `if cond then [ x ] else [ ]`.

**Project builds**
- Expose a new project's build through the flake, and add the same outputs to a project that already has one: `packages` (the default package), `checks` (build, tests, linters, formatter check) and `devShells`, so `nix build` and `nix flake check` build and test it; use the language's Nix builder (the table in Detail) rather than a hand-rolled `mkDerivation` that fetches dependencies at build time. An existing repository with no flake gets a proposal to add one, not an unasked addition.
- Hand a fetched third-party asset (`fetchurl` with a pinned hash, a `flake = false` input, a nixpkgs package) to the build through an environment variable or a copy in `preBuild`.
- Generate files in a derivation: `pkgs.formats` or `writeText` for configuration, the language builder for code; prefer a builder that works from the project's own lock file (crane, `buildGoModule`, `buildNpmPackage`) over checked-in `*2nix` output (`Cargo.nix`, `node-packages.nix`).
- Build option documentation in the flake: `pkgs.nixosOptionsDoc { options = …; }` gives `optionsCommonMark`, which an mdBook package includes.

**Evaluation performance**
- Avoid import-from-derivation (IFD) in modules; it forces a build during evaluation and blocks `nix flake check` from staying fast.

**Tooling**
- Format with `nixfmt` where the repository uses it (RFC 166); otherwise match the file's existing style.
- Run the checks the task names. When it names none, run `statix check` and `deadnix`.

### Defaults

Standard library first; the table below names the exceptions worth reaching for. A new dependency still needs a reason. Last reviewed: 2026-11.

| Job | Default | Alternative or avoid |
|---|---|---|
| Scripts | `writeShellApplication` | avoid `writeShellScript(Bin)` without checks |
| Config files | `pkgs.formats.<fmt>` | avoid string templating |
| Source filtering | `lib.fileset` | avoid `builtins.filterSource` |
| Formatting | `nixfmt` (RFC 166) | — |
| Linting | `statix`, `deadnix` | — |
| Secrets | sops-nix (`sops`) or agenix (`ragenix`) runtime paths | never Nix strings |
| Pinning | flake inputs | `npins` when the project isn't a flake at all |

## Detail

### Evaluation and laziness

Nix has no runtime concurrency model to speak of; the equivalent discipline is understanding laziness. An attribute set's values are not computed until something forces them, so a derivation can reference `config.services.foo.package` freely inside a `let` binding without triggering evaluation of unrelated parts of the configuration. This is what makes the module system's mutual references between options work, but it also means a mistake that would be an immediate error in a strict language (an infinite loop, a missing attribute) may not surface until a specific attribute is evaluated, sometimes far from where the mistake was written.

`import nixpkgs { }` with no arguments implicitly reads the evaluating user's ambient configuration (`~/.config/nixpkgs/config.nix`, `NIXPKGS_CONFIG` and `~/.config/nixpkgs/overlays`), so the same expression can evaluate differently on different machines. Pass `config` and `overlays` explicitly, or evaluate through a flake's `legacyPackages.${system}`, so the expression's result depends only on its declared inputs.

`rec` introduces mutual recursion between an attribute set's own fields, which is exactly what makes it easy to accidentally shadow a name or create a reference cycle. A `let ... in { }` block gives the same convenience of naming intermediate values without letting the attribute set's own fields see each other:

```nix
# bad
rec {
  name = "myapp";
  version = "1.0";
  fullName = "${name}-${version}";
}

# good
let
  name = "myapp";
  version = "1.0";
in
{
  inherit name version;
  fullName = "${name}-${version}";
}
```

`mkDerivation` has its own version of this problem, where `finalAttrs:` gives access to the derivation's own final (post-override) attributes without the ambiguity of `rec`:

```nix
stdenv.mkDerivation (finalAttrs: {
  pname = "myapp";
  version = "1.0";
  installPhase = ''
    install -Dm755 myapp $out/bin/${finalAttrs.pname}
  '';
})
```

### Naming and layout

A top-level `with pkgs;` (or `with lib;`) at the head of a file makes every unqualified name in the file ambiguous: a reader (and a static analyzer) cannot tell whether `writeText` came from `pkgs` or from some other `with` further up, and a later addition to the `with`-ed set can silently shadow a local variable. Use `inherit (lib) mkOption types mkIf;` at the top of a `let` block, or qualify names with `lib.` directly. A small, local `with pkgs; [ a b c ]` inside a package list is tolerated; the rule is against the top-level form that spans the whole file. `meta = with lib; { ... };` still appears in older nixpkgs code, but nixpkgs is removing it, so do not copy it.

```nix
# bad
with lib;
{
  options.services.foo.enable = mkEnableOption "foo";
}

# good
{ lib, ... }:
let
  inherit (lib) mkEnableOption;
in
{
  options.services.foo.enable = mkEnableOption "foo";
}
```

### Types and API design (modules)

A NixOS or Home Manager module follows a fixed shape: a function of `{ config, lib, pkgs, ... }` returning an attribute set with `imports`, `options` and `config`. Bind `cfg = config.services.foo;` in the module's `let` block so the rest of the module reads `cfg.port` instead of the fully qualified path everywhere.

`mkOption` always takes a `type`. `types.anything` and `types.attrs` accept whatever the caller gives them, so a typo in an option name, or a value of the wrong shape, evaluates without error until something downstream chokes on it. Reach for the specific type the value actually has: `types.port`, `types.path`, `types.str` for single-line text, `types.lines` for multi-line text, `types.enum [ "a" "b" ]` for a closed set of choices, `types.nullOr`, `types.listOf`, `types.attrsOf` and `types.submodule` for structured data.

```nix
# bad: accepts anything, documents nothing about shape
options.services.foo.settings = lib.mkOption {
  type = lib.types.attrs;
  default = { };
};

# good: RFC 42 freeform settings typed by the format they generate
options.services.foo.settings = lib.mkOption {
  type = (pkgs.formats.toml { }).type;
  default = { };
  description = "Settings written verbatim to foo's TOML config file.";
};
config.environment.etc."foo.toml".source =
  (pkgs.formats.toml { }).generate "foo.toml" cfg.settings;
```

`mkEnableOption "foo"` is shorthand for a `types.bool` option defaulting to `false` with a standard description; writing that out by hand adds nothing and drifts from the convention other modules follow. `mkPackageOption pkgs "foo" { }` does the same for a package choice, including the standard `defaultText`.

`default` values that reference `pkgs` or `config` need an explicit `defaultText` (usually `lib.literalExpression "pkgs.foo"`), because the actual default is only meaningful once those are resolved, and generated documentation needs something to show without evaluating the whole configuration.

Priorities decide which of several assignments to the same option wins: an option's own `default` is priority 1500 (lowest precedence, easiest to override), `lib.mkDefault` sets 1000, a plain assignment is 100, and `lib.mkForce` sets 50 (highest precedence). Reach for `mkDefault` when a module wants to suggest a value while leaving user configuration free to override it without `mkForce`; reserve `mkForce` for cases where the module must win over user-supplied configuration, since every `mkForce` is a value a downstream module or user cannot easily change.

`imports` must never depend on `config`; the module system needs the import list before it can resolve `config`, so a dependency there is a definitional infinite loop, not just a style problem.

RFC 42's freeform `settings` pattern replaces a mode where a module accepts a raw `extraConfig` string that gets pasted into a config file: `pkgs.formats.<fmt> { }` gives both a `.type` (for the option) and a `.generate` (for turning the attribute set into the actual file), so users get type-checking and merging for values the module doesn't have an explicit option for, instead of hand-writing config-file syntax inside a Nix string.

### Error handling (assertions and warnings)

Nix's type system does not express "these two options are mutually exclusive" or "this value must be one of these three strings when that other option is set." The module system's `assertions` and `warnings` lists cover that gap:

```nix
config = {
  assertions = [
    {
      assertion = cfg.enable -> cfg.port != null;
      message = "services.foo.port must be set when services.foo.enable is true";
    }
  ];
};
```

An assertion fails the build with a clear message at evaluation time; without one, an invalid combination either evaluates to something silently wrong or fails deep inside a derivation build with a much less useful error.

### Resource handling (derivations)

A derivation is Nix's unit of resource acquisition and release: it declares its inputs (`buildInputs`, `nativeBuildInputs`), and a store path stays until garbage collection finds nothing referring to it. Pin every source: `builtins.fetchurl` and `fetchTarball` without a hash are impure, meaning two evaluations of the same expression can silently fetch different content and produce different store paths. Always supply the hash nixpkgs' fetchers expect.

`writeShellApplication` is the default for a script with dependencies, because it runs the script through ShellCheck at build time and sets `set -o errexit -o nounset -o pipefail`, catching a whole class of shell-scripting mistakes before the script ever runs:

```nix
# bad: no checks, no PATH management
pkgs.writeShellScriptBin "deploy" ''
  ssh "$HOST" "systemctl restart myapp"
'';

# good: ShellCheck at build time, runtimeInputs on PATH, safe shell options set
pkgs.writeShellApplication {
  name = "deploy";
  runtimeInputs = [ pkgs.openssh ];
  text = ''
    ssh "$HOST" "systemctl restart myapp"
  '';
}
```

Reach for `runCommand` (which can be substituted from a binary cache or built remotely) for real build steps, and `runCommandLocal` only for cheap steps where forcing a local build avoids more overhead than it costs (a small text transform, a symlink farm).

`lib.getExe pkg` resolves to `${pkg}/bin/<mainProgram>` using the package's declared `meta.mainProgram`, so a script referencing another package's default binary keeps working if that binary's name ever changes. `lib.getExe' pkg "name"` takes the executable name directly instead and does not consult `meta.mainProgram`, for a package that installs more than one binary or declares none as the main one. Hardcoding `${pkg}/bin/name` is acceptable where the surrounding code already writes paths that way; it just loses the rename safety `getExe` provides.

### Testing

`nix flake check` evaluates the flake's outputs, each `nixosConfigurations` entry among them, and builds `checks`; it does not evaluate Home Manager configurations unless a check does. It is the full check for a change to `flake.nix`, a module, or a derivation. For the short check of the outputs a change affects, prefer `nix build --no-link`, since `--no-link` avoids leaving a `result` symlink as a GC root the working tree doesn't need.

For NixOS modules with meaningful runtime behavior, a `nixosTest` (a full VM-based integration test) is the standard way to verify a service actually starts and behaves correctly, not just that its module evaluates without error.

### Project builds

A language-specific nixpkgs builder handles a project's usual build command (`cargo build`, `go build`, `npm install` and so on) so the flake's `packages` and `checks` outputs can build it directly. Most of these vendor dependencies through a pinned hash instead of letting the build reach the network and replace `mkDerivation` outright; Gradle's is a hook added to `mkDerivation` instead.

| Language | Builder | Notes |
|---|---|---|
| Rust | crane (`crane.mkLib pkgs`) | see rust.md, `### Nix build` |
| Go | `buildGoModule` | needs `vendorHash` |
| JS/TS | `buildNpmPackage` | needs `npmDepsHash`; pnpm projects use `fetchPnpmDeps` + `pnpmConfigHook` with a pinned `pnpm_<major>` (older nixpkgs: `pnpm.fetchDeps`/`pnpm.configHook`) |
| Python | `python3Packages.buildPythonApplication` | `pyproject = true` with a `build-system` |
| PHP | `php.buildComposerProject2` | needs `vendorHash` |
| JVM (Gradle) | `stdenv.mkDerivation` with the `gradle` hook | `mitmCache = gradle.fetchDeps { … }`, lockfile `deps.json` |
| JVM (Maven) | `maven.buildMavenPackage` | needs `mvnHash` |

A third-party asset copied into the repository records neither where it came from nor its version, and nothing updates it. A second package manager adds a lock file, a dependency tree and a build step for one file. `fetchurl` with a hash records the origin and fails the build when the upstream file changes. For example, htmx in a Rust service is `htmx.min.js` fetched with `fetchurl` and handed to the build through an environment variable or a copy in `preBuild`.

Checked-in generator output drifts from its input and hides the real change in review.

`pkgs.nixosOptionsDoc { options = …; }` returns `optionsCommonMark` (also `optionsJSON` and `optionsAsciiDoc`). An mdBook package in the flake includes it as a chapter, so the book is rebuilt with the modules and cannot go stale.

### Performance

Import-from-derivation (IFD) means the evaluator must build something before it can continue evaluating the rest of the expression tree; evaluation stops and waits for that build, which slows down `nix flake check` and every build that depends on the same input. Avoid it in modules that are evaluated on every rebuild; where a build-time computation is unavoidable, isolate it behind a package output that's only evaluated when actually needed, not as a dependency of the top-level module tree.

`lib.optional cond value`, `lib.optionals cond values`, `lib.optionalString cond string` and `lib.optionalAttrs cond attrs` read more directly than `if cond then [ value ] else [ ]` and avoid a common mistake of forgetting the empty-list branch:

```nix
# bad
buildInputs = (if withSsl then [ pkgs.openssl ] else [ ]) ++ [ pkgs.zlib ];

# good
buildInputs = lib.optional withSsl pkgs.openssl ++ [ pkgs.zlib ];
```

### Security pitfalls

Every string embedded in a derivation or a NixOS configuration ends up world-readable in `/nix/store`, because the store has no per-file access control beyond the store's own permissions, and store paths are content-addressed and cached, so a secret placed there can also end up in a binary cache. Never write a password, API key or private key as a Nix string. Reference a path that resolves to a runtime-only location. sops-nix keeps secrets in encrypted YAML, JSON or binary files whose recipients are listed in `.sops.yaml`, edited with `sops`; it decrypts them at activation under `/run/secrets` and exposes each as `config.sops.secrets."<name>".path`. agenix keeps each secret as an age-encrypted file under `secrets/`, declared with its recipients in `secrets/secrets.nix` and edited with `ragenix -e`, decrypts it at activation into a runtime directory outside the store and exposes it as `config.age.secrets."<name>".path`; systemd's `LoadCredential=` mechanism does the equivalent for a single service, handing the secret over as a file under `$CREDENTIALS_DIRECTORY`, not through its environment.

Harden a systemd service definition with the sandboxing options nixpkgs already models as NixOS options: `DynamicUser = true` avoids a dedicated persistent system user, `ProtectSystem = "strict"` and `ProtectHome = true` make most of the filesystem read-only to the service, `PrivateTmp = true` gives it its own `/tmp`, `NoNewPrivileges = true` blocks privilege escalation via setuid binaries, and a scoped `CapabilityBoundingSet` removes capabilities the service doesn't need. Run `systemd-analyze security <unit>` after writing a service definition; it scores the unit's exposure and names the specific settings that would tighten it further.

### Dependencies (flake inputs)

Pin `nixpkgs` and every other flake input through `flake.nix`'s `inputs`, and let inputs that themselves depend on nixpkgs follow the top-level one with `inputs.foo.inputs.nixpkgs.follows = "nixpkgs"`, so the flake doesn't end up building two different `nixpkgs` evaluations into one closure. Update one input at a time with `nix flake update <name>` so a lockfile diff is reviewable and attributable to the change that needed it; the older `nix flake lock --update-input <name>` still works but is deprecated in favor of `nix flake update`. Avoid `nix flake update` with no argument unless the task is specifically a full update.

Avoid an unpinned `<nixpkgs>` search-path lookup; it resolves through `NIX_PATH`, which varies by machine and user, breaking exactly the reproducibility a flake's `inputs` are meant to provide.

### Tooling

Run these through the project's toolchain, typically `nix develop --command <tool> …`:

- `nixfmt <files>` (or the repository's chosen formatter, run via `treefmt` if configured) — formatting per RFC 166's official style, where the repository has adopted it.
- `statix check .` — common anti-pattern lints (`with` misuse, unnecessary `rec`, redundant `if`/`then`/`else`, and similar).
- `deadnix .` — unused bindings and attributes.
- `nix flake check` — evaluates all outputs and runs declared checks.
- `nix build --no-link .#<output>` — validates that a specific output builds without leaving a GC root.
- `nix flake update <name>` — updates a single pinned input.

### Default libraries

`lib.fileset` makes a derivation's store path depend on the files it actually includes, not on the name of the containing directory; `builtins.filterSource` names the store path after the directory's basename, so the hash changes with what the checkout is called. `builtins.path { name = …; }` and `lib.fileset` fix the name.

### Anti-patterns

```nix
# bad: shallow merge silently drops nested keys from the first set
{ a = { x = 1; y = 2; }; } // { a = { y = 3; }; }
# result: { a = { y = 3; }; }  -- x is gone

# good: recursiveUpdate merges nested attribute sets
lib.recursiveUpdate { a = { x = 1; y = 2; }; } { a = { y = 3; }; }
# result: { a = { x = 1; y = 3; }; }
```

## Review checklist

**Hard violations**
- A top-level `with lib;` or `with pkgs;` spanning the whole file.
- An unpinned `<nixpkgs>` lookup path, or `import nixpkgs { }` with no `config`/`overlays`.
- A secret value written as a Nix string instead of referenced from a runtime path.
- `imports` that reference `config`.
- `//` used to merge attribute sets that have overlapping nested keys, where `lib.recursiveUpdate` was needed.
- An `mkOption` typed `types.anything` or `types.attrs` where a specific type was available.
- A `fetchurl`/`fetchTarball` call with no hash.
- A systemd service that lacks the hardening options in the rules (`DynamicUser`, `ProtectSystem`, `NoNewPrivileges` and the rest) without a stated reason.
- A bare unquoted URL literal.
- A new project added to the repository with no flake exposing its build (`packages`/`checks`/`devShells`).
- A third-party file copied into the repository, or a second package ecosystem (`package.json`, `node_modules`) added to fetch one, where a Nix fetcher would do.
- Generator output or hand-written option documentation checked in where the flake could build it.

**Judgment calls**
- Whether `mkDefault` or a plain assignment is the right priority for a given default.
- Whether to propose a flake now for an existing repository that has none, or leave it out of scope for the current change; never add one unasked.
- Whether a small, scoped `with pkgs; [ ... ]` inside a list is clearer than spelling out `pkgs.` on each entry.
- Whether a freeform `settings` option (RFC 42) or a set of explicit `mkOption`s better fits the target config format.
- Whether an `assertions` entry is needed for a given option combination, or the type system already rules it out.
- Whether a derivation step justifies `runCommand` (remote-buildable) over `runCommandLocal`.
- Whether an IFD-avoiding restructure is worth the added indirection for a rarely-evaluated path.
- A dependency other than the Defaults table's pick for a job the table covers, without a stated reason.

## Sources

- nix.dev best practices: https://nix.dev/guides/best-practices
- Nixpkgs manual, trivial builders: https://nixos.org/manual/nixpkgs/unstable/#sec-trivial-builders
- NixOS manual, writing modules: https://nixos.org/manual/nixos/unstable/#sec-writing-modules
- RFC 42 (settings option): https://github.com/NixOS/rfcs/blob/master/rfcs/0042-config-option.md
- RFC 166 (nixfmt formatting standard): https://github.com/NixOS/rfcs/blob/master/rfcs/0166-nix-formatting.md
- Nixpkgs manual, languages and frameworks: https://nixos.org/manual/nixpkgs/unstable/#chap-language-support
- crane docs: https://crane.dev/
