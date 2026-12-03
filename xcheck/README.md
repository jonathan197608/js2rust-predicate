# cargo-xcheck

`cargo xcheck` —— 检查 GraphQL 源码里 `@filter(js: …)` 内嵌谓词的站点，
生成可 `include_str!` 内联的清单，并对每条文本做编译门禁。

逻辑放在 `js2rust-predicate` 仓库的 `xcheck/` 成员（`publish = false`），
装一次即可在任意仓库使用同一条命令。

## 安装

```text
cargo install --path xcheck          # 在 js2rust-predicate 仓库根目录
```

`cargo` 会把 `PATH` 里的 `cargo-xcheck` 当子命令：

```text
cargo xcheck sites
cargo xcheck manifest
cargo xcheck report
cargo xcheck version      # 或 --version：看工具链接的编译器版本
```

## 三条命令

| 命令 | 作用 | 退出码 |
| --- | --- | --- |
| `cargo xcheck sites [--root <dir>]` | 列出全部站点（位置、静态/动态、字符数）与去重计数 | 有解析失败即 1 |
| `cargo xcheck manifest [--root <dir>] [--out <file>]` | 重新生成清单，`--out` 缺省 `<root>/filter-manifest.txt` | 有解析失败即 1，不写文件 |
| `cargo xcheck report --manifest <file> [--root <dir>]` | 唯一门禁：解析、动态文本、编译、清单漂移 | 任一不过即 1 |
| `cargo xcheck version` / `--version` | 打印自身版本与链接的 `js2rust-predicate` 版本 | 0 |

`--root` 缺省为当前目录；`report` 必须显式给 `--manifest`，不在仓库里猜路径。
CI 里跑 `cargo xcheck report --root <dir> --manifest <file>`，失败即 fail job，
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
5. **清单漂移**：重新生成的内容与入库文件逐字节比较，首个差异字节会打出来。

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
