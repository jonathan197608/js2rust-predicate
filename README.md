# js2rust-predicate

Compiles the small, side-effect-free JavaScript predicates found in GraphQL directives
(`@filter(js: "...")`) into pure Rust evaluators at compile time: no JS engine, zero
transitive dependencies, and no allocation on the hot path for the common predicate shapes
(see the caveats under "Performance").

Since 0.1.17 date parsing lives in [`js2rust-jsrt`](https://crates.io/crates/js2rust-jsrt)
(only its `date` module, pure integer arithmetic); beyond that the runtime has no other
dependencies.

zero transitive dependencies · no features · `#![forbid(unsafe_code)]` · edition 2024 · MSRV 1.96

API docs on docs.rs are generated from the source and written in English. The original Chinese
versions of those doc comments are kept in the repository under `docs/zh-CN/`, one page per
source file (that directory is not shipped in the crate).

## What it does

At startup it compiles a JS predicate (a few statements plus a final expression) into an
internal node tree; from then on every row is just pointer walks and comparisons — no
parsing, no JSON serialization, no allocation. It answers exactly one question: do `item`
and `params` satisfy the condition?

What it does not do: JS engine, functions/loops/regex, assignment expressions
(statement-level assignments only write already-declared locals), caching, JSON parsing,
async-graphql adapters. This crate does **not** depend on `js2rust` — that is a build-time
codegen tool that emits `.rs` sources, while this crate produces an in-memory `Program`.

## Tooling in this repository

`xcheck-core/` (lib `xcheck_core`) plus `xcheck/` (package `cargo-xcheck`), both published
to crates.io in lockstep with this crate. Scanning, deduplication, manifest rendering and
gates have exactly one implementation, in `xcheck-core`, shared by both entry points:

```rust,ignore
// consumer build.rs: one line writes the manifest into $OUT_DIR, then include_str! it
fn main() {
    xcheck_core::build::emit();
}
```

```text
cargo install cargo-xcheck --version 0.1 --locked
cargo xcheck version                          # which tool build and which compiler
cargo xcheck report --root <source-dir>       # parse / dynamic text / compile gates
cargo xcheck manifest --out target/xxx.txt    # only when a copy must be kept
```

The manifest is a build artifact: it is not committed and never serves as a cross-branch
merge baseline. See `xcheck-core/README.md` and `xcheck/README.md`. At runtime the main
crate depends only on the zero-dependency `date` module of `js2rust-jsrt`; tooling
dependencies (including `async-graphql-parser`) stay inside `xcheck-core/`.

On Windows mapped/virtual drives, `warn: could not canonicalize path ...` lines printed
before `cargo xcheck` output come from the rustup 1.29.0 proxy looking up directory
toolchain overrides (`src/settings.rs::path_to_key`), not from `cargo-xcheck` (which never
calls `canonicalize`, and whose `version` does no filesystem I/O). Run an explicit toolchain
(`cargo +stable xcheck ...` or `RUSTUP_TOOLCHAIN`), invoke `cargo-xcheck` directly, or
upgrade rustup once the directory-identity lookup fix is released.

## Usage

`Program` is immutable and `Send + Sync`, so it can be shared behind an `Arc`; caching is
the caller's business.

```rust,ignore
use js2rust_predicate::{compile, Data, Kind};

let program = compile("item.status.status_id !== 0 && params?.codes?.includes(item.code)")?; // once at startup
let hit: bool = program.eval(row, Some(params))?;                                            // once per row
```

`eval` takes a single `D`. When row data and `params` come from different libraries, use an
enum covering both and implement `Data`: the lifetime on `Data<'a>` lets `as_str` borrow the
underlying `&'a str` directly (zero copy); write the impl in its covariant form
`impl<'a, 'x: 'a> Data<'a> for AnyVal<'x>` so a short-lived `Program` borrow can pair with
longer-lived data. Full example: `examples/serde_json_adapter.rs`.

## Syntax contract

**Supported**: numbers (including `.5` / `0.` / exponent), strings, `true`/`false`/`null`,
array literals; `item`/`params`; `.name` / `?.name` / `["name"]` / `[0]`; comparisons
`=== !== == != > >= < <=`; logical `&& || !`, nullish coalescing `??` (takes the right side
only when the left is `null`/`undefined`, so `0` / `''` / `false` survive untouched; mixing
it with `&&`/`||` at the same level requires parentheses, as in JS); multi-statement
`const`/`let`/`var` (the last statement is the result); statement-level
`if (cond) { … } else { … }` (`else if` chains, braces optional on single-statement
branches; conditions use JS truthiness and only the matching branch runs; **an array
literal cannot be the condition** — `if ([])` is always true in JS, but array literals are
only allowed as `.includes` receivers, while arrays from row data work fine as conditions);
statement-level assignment to already declared `var`/`let`; whitelisted calls `.includes`,
`.some(c => expr)`, `.indexOf`, `.startsWith`, `.endsWith` (the last two take one argument
only), `Array.isArray`, `parseInt(str[, radix])`; `.length`; template literals with
constant fragments only.

**Not supported** (compile-time `Unsupported` with `offset`): regex, loops, function
declarations, declarations inside `if` branches, `typeof` (predicate evaluation only — the
`nulls` compile-time check API does recognize `typeof x === "undefined"`, see below),
`f?.()`, `map`/`filter`/`reduce`, methods outside the whitelist, object literals,
`instanceof`, `in`, legacy leading-zero octal (including `01.5`), lone surrogates
`\uXXXX`, arithmetic other than division (`+`, `%`), `Date` year/month/day constructors and
`Date.parse`, `Math` methods other than `floor`, raw newlines inside quoted strings
(template literals are the opposite: raw newlines are supported, with CRLF/CR normalized to
LF), and multiple declarations without semicolons. JS-legal but out-of-contract forms also
fail loudly: `0b`/`0o` prefixes, numeric separators `_`, nested template literals, trailing
backslash line continuations.

Numbers accept `.5`, `0.`, decimal and exponent forms; string escapes support
`\n \r \t \v \b \f \0 \\ \' \" \/ \$`, `\xHH`, `\uXXXX`, `\u{...}` and surrogate pairs
(e.g. `\uD83D\uDE00`).

Dates and arithmetic (since 0.1.5; 0.1.6 fixed Date object semantics and TimeClip; 0.1.7
aligned legacy parsing and global constants):

**Supported**: `new Date()`, `new Date(str|num|Date|null|bool|array)`, `Date.now()`,
`.getTime()`, the `NaN`/`Infinity`/`-Infinity` constants, `Math.floor(x)` and the
`- * /` operators. **Not supported**: multi-argument forms such as `new Date(y,m,d)`,
`Date.parse`/`Date.UTC`/`Date.prototype`, Date methods other than `.getTime()`
(`getFullYear` and friends), `Math` methods other than `floor`, `+`/`%` (express time
windows with `- * /`). `Math.floor` may omit its argument (= NaN) and ignores extra
arguments (unlike the single-argument whitelist of `parseInt(str, radix)`).

`new Date(str)` accepts `YYYY-M-D[ T]HH:MM[:SS[.mmm]][Z|±HH[:MM]]`: a **zero-padded
date-only** string means UTC midnight (the ECMAScript Date-only form); a **non-zero-padded
date-only** string (`2024-1-1`) and a **date-time without a zone suffix** are read as
`+08:00` (matching the quickjs legacy path); `Z`/`±HH:MM` are honored; `24:00:00` rolls to
the next midnight; fractional seconds of any length are truncated to the first 3 digits.
Slashes (`2024/01/01`, `01/02/2024`), single-value years and natural language are
implementation-defined legacy parsing that falls outside the contract and yields `NaN`;
empty strings and invalid calendar dates (e.g. `2024-02-30`) yield `NaN`, after which
comparisons are always `false` (fail-closed).

The numeric globals `NaN` / `Infinity` / `-Infinity` are available (`item.x !== NaN`,
`1/0 === Infinity`); shadowing them (`const NaN = ...`) is rejected at compile time.

`Date` is an **object**, not a millisecond number:

- it is always truthy (`!new Date(0)` is `false`);
- `==` against a number/boolean/null/undefined is always `false` (`new Date(0) == 0` is
  `false`); comparing with a string or a Date needs `Date.prototype.toString` or reference
  identity → `Unsupported` at evaluation time;
- `===` with a Date on both sides needs reference identity → `Unsupported` (rejected at
  compile time; the same applies when the value flows through locals, aliases and
  `&&`/`||`/`??`). **Note**: unlike JS, `a === a` (a variable compared with itself, `true`
  in JS) and `const b = a; b === a` (alias comparison, `true` in JS) are rejected as well —
  proving at compile time that two slots point at the same object is not cheap, and a false
  rejection beats a silently wrong answer; write `true` when you want a constant result.
  Comparing two distinct `new Date(...)` values is `false` in JS anyway, so behavior
  matches; a Date and a primitive always differ in type, hence always `false`;
- Date arguments to string methods and template interpolation fail closed (the default
  ToString is a localized time string); `parseInt(date)` is `NaN`;
- `Date.now()` returns **integer** milliseconds; `new Date(number)` truncates toward zero
  per TimeClip, normalizes `-0` to `+0`, and treats anything beyond ±8.64e15 as an invalid
  date.

The argument shape of `.getTime()` is validated at compile time (no arguments allowed) and
the base type at evaluation time: only real Date values work, so `Date.now().getTime()`,
`(1).getTime()` and `item.a.getTime()` raise `Type` at runtime (TypeError in JS) instead of
silently returning a number; local aliases (`const d = new Date(0); d.getTime()`) work.

## Key semantics

| Item | Rule |
|---|---|
| Result type | **must be boolean**; a final value of `undefined`/number/string → `Runtime`, with no truthiness fallback (matching rquickjs `eval::<bool>`) |
| Missing key | `undefined`, which is not `null`; `undefined !== 0` is true, `null == undefined` is true |
| `params` absent | equivalent to `{}`, not `undefined` |
| `NaN`/`Infinity` | global numeric constants; `x === NaN` is always false; `new Date`/`parseInt` on arrays of references join first and are then treated as strings |
| `parseInt` | the radix argument has real semantics: 2–36 are valid (16 allows a `0x` prefix, `parseInt('ff', 16)` = 255), 0 or absent means auto, out-of-range and 1 are always NaN; radix goes through ToPrimitive (`'16'`/`['16']` both work); zero arguments and a trailing comma are legal (`parseInt()` = NaN), a third argument is ignored as in JS |
| `===` / `==` | types first; `==` covers primitives only; numbers are f64 (precision loss above 2^53). Reference-to-reference `===` (`item.o === item.o`) and reference arguments to array methods → `Unsupported` (the cursor carries no identity) — **self-comparison at the root is rejected too** (`item === item` is `true` in JS; statically decidable, but handled uniformly with the existing rejection surface, so write `true` for a constant result); when the row data is `null`, `item === item` takes the primitive path and returns `true` (as in JS); a reference compared with a primitive is always false; a reference in `==` / relational comparison → `Unsupported` (needs ToPrimitive) |
| `.includes` / `.indexOf` | substring on strings / `SameValueZero` on arrays (`NaN` finds itself, `±0` interoperate); `.indexOf` returns `-1` when absent |
| `.startsWith` / `.endsWith` | string bases only; the argument goes through ToString (`2026` → `"2026"`); an empty string is always true; a second argument such as `.startsWith(x, 2)` is `Unsupported` at compile time |
| `.some` | the callback parameter shadows an outer binding of the same name; `null` and JS reserved words cannot be parameters (`undefined` is not reserved and works) |
| Date | object semantics (stores an instant): always truthy; `==` with number/boolean/null/undefined is always false, while other `==` and Date/Date `===` need ToString/reference identity → `Unsupported`; any comparison involving `NaN` is false; `.getTime()` holds only for real Date values (checked at evaluation time) |
| Arithmetic | `- * /` run ToPrimitive in the numeric domain on both sides (arrays join: `[1]-0` = 1, `[]` → 0; objects are always NaN), then compute in f64, so `x/0` → `±Inf` and `0/0` → `NaN`; `+` and `%` stay out of contract; unary minus accepts any value (`-x` ≡ negated ToNumber, while `--x` decrement is still rejected) |
| `?.` | an empty base at any segment short-circuits the rest of the chain to `undefined`; a missing key yields only `undefined`, and later segments raise as in JS; parentheses `(item?.a).length` break the short circuit |
| `if` | conditions use JS ToBoolean (empty arrays/objects are true, `NaN`/`0`/`''` false, Date always true); only the matching branch runs; inside a branch only assignments and nested `if` are allowed (declarations in a branch are rejected — the flat slot model cannot express `var` hoisting and block scoping, so declare before the `if`); an array literal cannot be a condition |
| Subscripts / length | numeric subscripts are keyed by `String(n)` (`obj[0]` ≡ `obj["0"]`); `true`/`null`/`undefined` keys go through ToPropertyKey; an object's own `length` wins; strings and arrays in row data support `["length"]` (counted in UTF-16 code units, so an emoji counts as 2) — array literals are still only allowed as `.includes` receivers, so `[1,2]["length"]` does not compile |
| Edge cases | subscripts inside non-BMP code units (`"😀"[0]`, the lone surrogate in `"a😀b"[1]`) → `Unsupported`; dereferencing an empty base → `Runtime` (replicating TypeError); the very narrow numeric tie (`771558860699787.3` → `.3`, `.2` in Node) is documented in CHANGELOG |

Per-rule unit tests live in `src/semantics.rs`.

## Limits and errors

At most 1024 nodes (statements, conditions and expressions share the budget), depth ≤32
(`if` nesting shares it with expression nesting), slots ≤16 (bindings plus `.some`
parameters), a single access chain ≤64 segments, and operator chains at one level ≤64
segments; exceeding any of these → `Limit`; template interpolation shares the same budget.
The library has no panic paths (including on worker threads with small stacks: long chains
are cut during parsing, so `compile` never blows the stack through recursion). `Error`
kinds: `Syntax`/`Unsupported`/`Type`/`Runtime`/`Limit`. Whether an evaluation error fails
closed is up to the caller.

## Performance

Design target 150–400 ns/row. Smoke measurements (Apple Silicon, 200k rows, 4 clauses +
`.includes` + `?.`, common range across runs): 4 mixed clauses **120–350 ns/row**, a single
`.includes` (3/25/40 elements) **20–75 ns/row**, **zero heap allocations** on the hot path,
cold `compile` **10–100 µs** (sensitive to first load and system load, hence the wide
band). Benchmarks live in `examples/bench.rs` (std only, no criterion).

Zero allocation is a **hot-path** promise, limited to the path/comparison/substring shapes
in the examples; object numeric-key lookups, `parseInt(number)` and numbers passed to
string methods go through `format_num` and do allocate at evaluation time, while
compile-time constants are folded.

Why it is fast: compile once, then only walk the node tree per row; `enum Node` + `match`
inline well; constant folding, path pre-binding and prebuilt literal tables; borrowed
strings and fixed slot arrays.

## Compile-time check API (for codegen reuse)

`chain` turns a segment sequence into a generation plan, diagnostics and deterministic
names; `nulls` scans with this crate's lexer for `=== null` / `== null` / `=== undefined` /
`typeof … === "undefined"` / `void 0` (both loose and strict forms are recorded;
`NullMode` decides whether to report).

```rust
use js2rust_predicate::chain::{self, Chain, SegType, Step, Segment};

let segs = [
    Segment::field("detail", SegType::Optional, false),
    Segment::field("logistics_company", SegType::Optional, true),
];
let plan = chain::plan(&Chain::item(&segs));
assert_eq!(plan.steps()[0], Step::OptField("detail"));
assert!(plan.returns_option());
```

`Step` describes what a segment yields: `Field` is non-null, `OptField` nullable,
`MapField` is a dictionary key lookup, `Index`/`VarIndex` are always `Option`; a `?` is
recorded at the start of the next step and accounted via `Step::is_option()`.
`chain::jsdoc_map` recognizes `Object.<string, T>` / `{[k: string]: T}`, supports a
top-level `| null` / `| undefined` (including inside `{(...)}`), and
`MapType::seg_type()` then yields `SegType::Map` or the nullable `SegType::OptMap`. Names
are deterministic: chains of the same shape share a function name, collisions get `__2`,
reserved words get `_v`. Diagnostic codes are `E_*`/`W_*`; see `examples/chain_check.rs`
for a complete example.

## Audit

Before release the local regression corpus (not committed) must show zero differences; the
harness lives in `audit/` (`publish = false`; corpus and reports are gitignored):

```bash
cargo run -p audit --release -- extract --repo <target-repo> --out audit/corpus
cargo run -p audit --release -- compare --repo <target-repo>
```

`compare` replicates the directive stitching and the per-row `eval::<bool>` with rquickjs
(the same version as production) and compares "value + error kind", with numbers confirmed
by rerun. The corpus directory is gitignored; clear it before re-extracting so stale files
do not inflate the counts.

## License

MIT
