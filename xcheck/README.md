# cargo-xcheck

`cargo xcheck` —— 检查 GraphQL 源码里 `@filter(js: …)` 内嵌谓词的站点，
生成可 `include_str!` 内联的清单，并对每条文本做编译门禁。

本包只是命令行外壳：扫描、渲染、门禁的全部逻辑在 [`xcheck-core`](../xcheck-core/README.md)，
与消费方 `build.rs` 用的是同一份实现。两个包都发布到 crates.io，
装一次即可在任意仓库使用同一条命令。

## 安装

```text
cargo install cargo-xcheck --version 0.1 --locked
```

`cargo` 会把 `PATH` 里的 `cargo-xcheck` 当子命令：

```text
cargo xcheck sites
cargo xcheck manifest
cargo xcheck report
cargo xcheck version      # 或 --version：看工具链接的编译器版本
```

## 常见问题

### Windows 映射盘启动时出现 `warn: could not canonicalize path ...`

这组告警**不是 `cargo-xcheck` 打印的**：xcheck 自身不调用 `canonicalize`，`version`
子命令也不访问文件系统。告警来自 rustup 1.29.0 的代理（`cargo` 本身是 rustup shim）：
为查找目录级 toolchain override，它从当前目录向上逐级检查父目录，并对每个存在的目录
调用 `canonicalize_path`（`src/settings.rs::path_to_key` → `src/utils/mod.rs`）；
在 `GetFinalPathNameByHandle` 失败的映射盘（如云电脑的 `N:`）上每次回退都会打一行
`warn:`，所以目录有几级就出现几行。

绕过方式（任选其一）：

- 显式指定工具链跳过目录 override 查找：`cargo +stable xcheck version`，或设置
  `RUSTUP_TOOLCHAIN=stable`；
- 直接运行 `cargo-xcheck` 二进制（不经过 cargo/rustup 代理）；
- 升级 rustup 到已改为按目录标识（而非路径 canonicalize）查找 override 的版本。

## 三条命令

| 命令 | 作用 | 退出码 |
| --- | --- | --- |
| `cargo xcheck sites [--root <dir>] [--exclude <dir>]...` | 列出全部站点（位置、静态/动态、字符数）与去重计数 | 有解析失败即 1 |
| `cargo xcheck manifest [--root <dir>] [--out <file>]` | 重新生成清单，`--out` 缺省 `<root>/target/filter_manifest.txt` | 有解析失败即 1，不写文件 |
| `cargo xcheck report [--manifest <file>] [--root <dir>]` | 门禁：解析、动态文本、编译（给了 `--manifest` 再加清单漂移） | 任一不过即 1 |
| `cargo xcheck version` / `--version` | 打印自身版本与链接的 `js2rust-predicate` 版本 | 0 |

`--root` 缺省为当前目录。`--exclude` 可重复，用于跳过 vendored 工具目录等；
内置还会跳过 `.git`、`target`、`vendor`、`node_modules`、`dist`、`build`。

**清单默认写到 `target/`，不再往源码树写。** 清单是生成物：消费方走
`xcheck_core::build::emit()` 在 `build.rs` 里生成到 `OUT_DIR`，仓库里不放，
跨分支合并也就没有生成物可冲突。需要留档、对比两次发布时，用
`manifest --out <构建目录>` 生成到 `target/` 或 CI 产物目录。

`report` 不给 `--manifest` 时跳过「清单」项并打 `[SKIP]`；其余三项照旧。
CI 里跑 `cargo xcheck report --root <dir> --exclude tools`，失败即 fail job，
不要 `continue-on-error`。

## 它检查什么

1. **解析**：每个 `@filter(js: …)` 片段套进最小 GraphQL 文档，先按类型定义、
   再按查询上下文解析；解不出即失败。
2. **文本一致**：`js` 的文本只从解析器拿，不手写 dedent、不做 trim 或转义往返，
   所以与运行期 `@filter` 收到的字符串逐字节相同。
3. **动态文本**：解码后的 `js` 里出现 `${`、`%s` 或裸 `$`，说明还是宿主串拼出来的，
   判失败（值应当走 `params`）。
4. **编译**：每条唯一文本交给 `js2rust_predicate::compile()`，`Unsupported` 即为失败，
   打印站点与 offset。
5. **清单漂移**（仅在给了 `--manifest` 时）：重新生成的内容与该文件逐字节比较，
   首个差异字节会打出来。仓库里已不放清单，这一项用于校验归档副本。

## 清单格式

```text
# filter-manifest v1 crate=<crate 版本> parser=async-graphql-parser-7.2.1 sha256=<正文字节哈希>
<js>␞<path:line>␞<源码片段 sha256>␞<js>␞…
```

`␞` 是 `\u{1e}`；按字节切分、末尾带分隔符。`js` 原样保存（可含换行），
因此该文件要 `-text -diff`，禁止 EOL 转换。头行的 `crate` 取自
`js2rust_predicate::VERSION`，与依赖解析到的版本一致。

## 扫描边界

- 只扫 `.go` / `.js` / `.mjs` / `.graphql` / `.gql`，跳过 `.git`、`target`、
  `vendor`、`node_modules`、`dist`、`build`。
- 跳过指令定义 `directive @filter(js: String!, …) on FIELD`。
- 跳过注释里的示例（`// … @filter(js:)`、`* …`）。
- 跳过没有顶层 `js:` 形参的 `@filter(eq(…))`、`@filter(has(<…>))` 等形态。
- Go 原始串、JS 模板串里的块字符串直接按源码字节取；Go 双引号串的二级转义
  在首次解析失败后按宿主转义还原再试一次。
