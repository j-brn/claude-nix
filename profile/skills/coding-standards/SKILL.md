---
name: coding-standards
description: Coding standards for Rust, Nix, Java, Kotlin, TypeScript/JavaScript, Go, PHP, Python and Bash. Use when writing, editing or reviewing code in these languages.
---

Each file covers one language. Pick the file by the extension of the code you are touching:

| Extension | File |
| --- | --- |
| `.rs` | `rust.md` |
| `.nix` | `nix.md` |
| `.java` | `java.md` |
| `.kt`, `.kts` | `kotlin.md` |
| `.ts`, `.tsx`, `.js`, `.jsx`, `.mjs` | `typescript.md` |
| `.go` | `go.md` |
| `.php` | `php.md` |
| `.py`, `.pyi` | `python.md` |
| `.sh`, `.bash`, and scripts with a shell shebang | `bash.md` |

`structure.md` holds the structure rules that do not depend on a language. Read it together with every language file: for an edit, its `## Rules` section; for a review, the whole file including its checklist. The structure rules bind repositories the user owns, and project instructions override them only where they state the exception.

The repository's own documented standards and its formatter or linter configuration win over the language files; follow the conventions of the surrounding code first.

Each language file opens with a `## Rules` section, then continues with `## Detail`, `## Review checklist` and `## Sources`. For a specified edit, read from the top of the file to the `## Detail` heading. For a review, read that part and the `## Review checklist`. For a design decision, read the whole file.

The `## Rules` section ends with a Defaults table naming the library or tool to use for common jobs. When the repository already uses something else for that job, keep using it. For a choice that shapes the design, such as a web framework, a database or the library that reaches it, the default is only what to recommend: the user decides, and their choice wins.
