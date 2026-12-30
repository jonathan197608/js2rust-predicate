# cargo-xcheck

`cargo xcheck` — checks every `@filter(js: …)` site embedded in GraphQL sources, generates a
manifest that can be inlined with `include_str!`, and gates each text through the predicate
compiler.

This package is only the command-line shell: scanning, rendering and the gates all live in
[`xcheck-core`](../xcheck-core/README.md), the same implementation a consumer `build.rs` uses.
Both packages are published to crates.io, so one install gives every repository the same
command.

## Install

```text
cargo install cargo-xcheck --version 0.1 --locked
```

`cargo` picks up `cargo-xcheck` from `PATH` as a subcommand:

```text
cargo xcheck sites
cargo xcheck manifest
cargo xcheck report
cargo xcheck version      # or --version: which compiler version the tool is linked against
```

## FAQ

### `warn: could not canonicalize path ...` on Windows mapped drives

These warnings are **not printed by `cargo-xcheck`**: xcheck never calls `canonicalize`, and the
`version` subcommand does no filesystem I/O at all. They come from the rustup 1.29.0 proxy
(`cargo` itself is a rustup shim): while looking for a directory-level toolchain override it
walks up from the current directory and calls `canonicalize_path`
(`src/settings.rs::path_to_key` → `src/utils/mod.rs`) for every existing directory; on a mapped
drive where `GetFinalPathNameByHandle` fails (e.g. `N:` on a cloud desktop) every fallback
prints one `warn:` line, so you see one line per directory level.

Any one of these avoids it:

- pin the toolchain so the directory-override lookup is skipped: `cargo +stable xcheck version`,
  or set `RUSTUP_TOOLCHAIN=stable`;
- run the `cargo-xcheck` binary directly (bypassing the cargo/rustup proxy);
- upgrade rustup to a release that compares directory identities instead of canonicalizing
  paths.

## The commands

| Command | What it does | Exit code |
| --- | --- | --- |
| `cargo xcheck sites [--root <dir>] [--exclude <dir>]...` | lists every site (location, static/dynamic, character count) plus the deduplicated count | 1 if any site fails to parse, or if `--root` is not a readable directory |
| `cargo xcheck manifest [--root <dir>] [--out <file>]` | regenerates the manifest; `--out` defaults to `<root>/target/filter_manifest.txt` | 1 if any gate fails (nothing is written) |
| `cargo xcheck report [--manifest <file>] [--root <dir>]` | the gates: parse, dynamic text, compile (plus manifest drift when `--manifest` is given) | 1 if any gate fails |
| `cargo xcheck version` / `--version` | prints its own version and the linked `js2rust-predicate` version | 0 |

Each subcommand accepts only the options listed for it: `sites` does not take `--out`, `report`
does not take `--out` (it never writes), `manifest` does not take `--manifest`. Anything else
exits 2 with the usage line. Both `--root <dir>` and `--root=<dir>` are accepted.

`--root` defaults to the current directory. A `--root` that does not exist, or points at a file,
is a failure rather than an empty pass: a mistyped path scans zero sites, and every gate would
otherwise report OK. `--exclude` is repeatable and is meant for vendored tool directories; the
built-in skips are `.git`, `target`, `vendor`, `node_modules`, `dist` and `build`.

**The manifest is written under `target/`, never into the source tree.** It is a build
artifact: consumers have `xcheck_core::build::emit()` write it into `OUT_DIR` from `build.rs`,
so nothing is committed and cross-branch merges have no generated file to conflict over. To keep
a copy for archiving or for comparing two releases, generate it with
`manifest --out <build dir>` into `target/` or a CI artifact directory.

Without `--manifest`, `report` prints `[SKIP]` for the manifest item and runs the other gates
as usual. In CI run `cargo xcheck report --root <dir> --exclude tools` and let a failure fail
the job; do not use `continue-on-error`.

## What it checks

1. **Parse**: each `@filter(js: …)` snippet is wrapped in a minimal GraphQL document and parsed
   first as a type-system definition, then in query context; an undecodable snippet fails.
2. **Text identity**: the `js` text is only ever taken from the parser — no hand-written dedent,
   no trimming, no escape round trip — so it is byte-identical to the string the runtime
   receives from `@filter`.
3. **Dynamic text**: after decoding, `${`, `%s`, or a bare `$name` **outside** string literals
   in the `js` means the predicate is still stitched together at runtime and fails (such values
   belong in `params`). A `$` inside a string literal is left alone: `item.code === '$100'` is
   static text, not a placeholder.
4. **Compile**: every unique text goes through `js2rust_predicate::compile()`; **any** error
   fails, tagged with the site and offset and split by kind. `Unsupported` = the syntax is
   outside the predicate contract (bitwise ops, `**`, spread, `? :`, arrow functions outside
   `.some(x => …)`, most string/Math methods, built-ins other than `parseInt`/`Math.floor`):
   rewrite the predicate, or upgrade once upstream widens the contract. `Syntax`/`Limit`/`Type`
   = the `@filter` js itself is wrong, so fix the source.
5. **Manifest drift** (only with `--manifest`): the freshly rendered content is compared
   byte by byte with that file and the first differing byte is reported. The repository no
   longer carries a manifest, so this item is for archived copies.

## Manifest format

```text
# filter-manifest v1 crate=<crate version> parser=async-graphql-parser-7.2.1 sha256=<body bytes hash>
<js>␞<path:line>␞<source snippet sha256>␞<js>␞…
```

`␞` is `\u{1e}`; split by byte, trailing separator included. `js` is stored verbatim (it may
contain newlines), so the file needs `-text -diff` and no EOL conversion. The header `crate`
field comes from `js2rust_predicate::VERSION` and matches what dependency resolution picked.

## Scan boundaries

- Only `.go`, `.js`, `.mjs`, `.graphql` and `.gql`; `.git`, `target`, `vendor`, `node_modules`,
  `dist` and `build` are skipped, plus anything passed to `--exclude`.
- Directive definitions (`directive @filter(js: String!, …) on FIELD`) are not sites.
- Examples inside comments (`// … @filter(js:)`, `/* … */` including bodies without a leading
  `*`, a line-leading `#`) are not sites.
- Forms without a top-level `js:` argument (`@filter(eq(…))`, `@filter(has(<…>))`, …) are not
  sites.
- Block strings inside Go raw strings and JS template strings are taken from the source bytes
  as they are; a Go double-quoted string whose second-level escaping breaks the first parse is
  retried once after unescaping the host layer.
- Files that are not valid UTF-8 are reported as failures, not skipped silently.
