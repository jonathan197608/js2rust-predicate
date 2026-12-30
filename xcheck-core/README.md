# xcheck-core

**Scanning, deduplication, manifest rendering and the gates** for `@filter(js: …)` sites.
This is the only implementation of those four things:

- `cargo-xcheck` (`xcheck/`) is its command-line shell;
- a consumer `build.rs` calls [`build::emit()`] to write the manifest into `$OUT_DIR` in one line.

Published to crates.io alongside the rest of the repository; consumers depend on it by
version (`xcheck-core = "0.1"`).

## One line in build.rs

```rust,ignore
// consumer build.rs
fn main() {
    xcheck_core::build::emit();
}
```

```toml
[build-dependencies]
xcheck-core = "0.1"
```

Then inline the result (`OUT_DIR` is only visible to the package being compiled, so the
build script and the `include_str!` must live in the same package):

```rust,ignore
const MANIFEST: &str = include_str!(concat!(env!("OUT_DIR"), "/filter_manifest.txt"));
const SHA: &str = env!("FILTER_MANIFEST_SHA256");   // log it at startup to tie logs to a build
```

When the defaults need changing:

```rust,ignore
fn main() {
    xcheck_core::build::emit_with(|options| options
        .exclude("tools")
        .compile_check(false));
}
```

| Option | Default | Meaning |
| --- | --- | --- |
| `root` | nearest `[workspace]` root | found by walking up from `CARGO_MANIFEST_DIR`; never a hard-coded `..` |
| `out` | `$OUT_DIR/filter_manifest.txt` | a relative path is resolved against `OUT_DIR` |
| `exclude` | none | extra directory names or relative paths to skip; repeatable, added to the built-in `SKIP_DIRS` |
| `compile_check` | `true` | trial-compile every unique text before writing; **any** compile error fails the build (`Unsupported` = syntax outside the predicate contract, so rewrite the predicate or wait until upstream widens the contract; `Syntax`/`Limit` = the `@filter` js itself is wrong) |
| `sha_env` | `FILTER_MANIFEST_SHA256` | name of the fingerprint variable; `None` disables it |

## What it does at build time

1. **Scan**: directories only, never binary content; the `js` text is decoded by
   `async-graphql-parser 7.2.1`, the same path the consumer runtime uses, so block-string
   indentation and escaping cannot drift by a single byte. `@filter` examples inside comments
   (`// …`, `/* … */`, a line-leading `#`) are not sites — comment ranges are computed first,
   so trailing comments and block-comment bodies without a leading `*` are covered too.
2. **Validate**: a site that fails to parse, a `js` text that still carries a dynamic
   placeholder (`${`, `%s`, or a bare `$name` outside string literals), or a text that does not
   compile — all `panic`. In a build script there is nothing more expensive than a gate that
   fails silently; every message carries `path:line`.
3. **Declare watch paths**: one `cargo:rerun-if-changed` per **top-level** source directory
   (recursive, so newly added files are caught); loose files sitting directly in the root are
   watched file by file, otherwise `target/` would be dragged in. Note that as soon as any
   `rerun-if-changed` is declared, cargo stops re-running the script for "any file in the
   package".
4. **Write**: nothing is written when the content is unchanged (no mtime churn); a changed
   manifest is written and, on success, **not logged** — a build script's stdout is replayed
   from cargo's cache, so shouting "updated" on every build only misleads. The single
   exception is an empty manifest, which prints a `cargo:warning` (the usual sign that the
   root directory was derived from the wrong place).

Non-UTF-8 files are reported as failures instead of being skipped silently: a file that cannot
be read as UTF-8 cannot be proven free of sites.

## Manifest format

```text
# filter-manifest v1 crate=<crate version> parser=async-graphql-parser-7.2.1 sha256=<body bytes hash>
<js>␞<path:line>␞<source snippet sha256>␞<js>␞…
```

`␞` is `\u{1e}`; fields are split by byte and the last record also ends with a separator. `js`
is stored verbatim (it may contain newlines), so the file must be handled with `-text -diff`
and no EOL conversion. The `crate` field of the header comes from
`js2rust_predicate::VERSION`, i.e. the version that dependency resolution picked; a dependency
bump therefore refreshes the header automatically.

## Determinism

Byte-order sorting, `/`-normalized paths, LF line endings, no timestamps, host names or
absolute paths. Source line endings are normalized (`\r\n` / `\r` → `\n`) **before** the snippet
hash, so a CRLF checkout and an LF checkout of the same tree produce the same bytes; spot check
the sha once across platforms and let the write-before-compare in `build.rs` cover the rest.

## Relation to the CLI

The CLI keeps only argument parsing and exit codes:

```text
cargo xcheck sites    [--root <dir>] [--exclude <dir>]...              list sites
cargo xcheck manifest [--root <dir>] [--exclude <dir>]... [--out <file>]  generate / refresh (defaults to target/)
cargo xcheck report   [--root <dir>] [--exclude <dir>]... [--manifest <file>]  gates (without --manifest the manifest item is skipped)
cargo xcheck version                                                  tool and compiler versions
```

[`build::emit()`]: https://docs.rs/xcheck-core/latest/xcheck_core/build/fn.emit.html
