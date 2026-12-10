# xcheck-core

`@filter(js: …)` 站点的**扫描、去重、清单渲染、门禁**，只有这一份实现：

- `cargo-xcheck`（`xcheck/`）是它的命令行外壳；
- 消费方 `build.rs` 调 [`build::emit()`] 一句话把清单生成到 `$OUT_DIR`。

`publish = false`：跟着仓库走 subtree 或 path 依赖，不经 crates.io。

## 在 build.rs 里一句话生成清单

```rust,ignore
// 消费方 pgorm/build.rs
fn main() {
    xcheck_core::build::emit();
}
```

```toml
[build-dependencies]
xcheck-core = { path = "../tools/js2rust-predicate/xcheck-core" }
```

生成后这样内联（`OUT_DIR` 只对被编译包自身可见，所以 build.rs 与 `include_str!`
必须落在同一个包里）：

```rust,ignore
const MANIFEST: &str = include_str!(concat!(env!("OUT_DIR"), "/filter_manifest.txt"));
const SHA: &str = env!("FILTER_MANIFEST_SHA256");   // 打进启动日志，能与构建产物对上
```

需要改参数时：

```rust,ignore
fn main() {
    xcheck_core::build::emit_with(|options| options
        .exclude("tools")
        .compile_check(false));
}
```

| 参数 | 缺省 | 说明 |
| --- | --- | --- |
| `root` | 最近的 `[workspace]` 根 | 从 `CARGO_MANIFEST_DIR` 向上找，不硬编码 `..` |
| `out` | `$OUT_DIR/filter_manifest.txt` | 相对路径按 OUT_DIR 解释 |
| `exclude` | 无 | 额外跳过的目录名或相对路径，可重复；与内置 `SKIP_DIRS` 叠加 |
| `compile_check` | `true` | 生成前逐条试编译，`Unsupported` 即失败 |
| `sha_env` | `FILTER_MANIFEST_SHA256` | 指纹变量名，`None` 表示不注入 |

## 它在构建期做什么

1. **扫描**：只走目录、不读二进制内容；`js` 文本交给 `async-graphql-parser 7.2.1`
   解出，与消费方运行期同一条路径，块字符串缩进与转义不会两边差字节。
2. **校验**：站点解析失败、`js` 里仍有 `${` / `%s` / `$` 插值、或编译器不支持，
   都是 `panic`——构建脚本里没有比「门禁静默失效」更贵的处理方式，报错带 `path:line`。
3. **声明监视**：按源码文件所在的**顶层目录**发 `cargo:rerun-if-changed`（目录递归，
   新增文件也能捕获）；直接躺在根目录下的散文件只盯文件本身，否则 `target/` 会被算进去。
   注意：一旦声明了任意一条 `rerun-if-changed`，cargo 就不再按「包内任意文件」自动重跑。
4. **写盘**：内容不变不落盘（避免 mtime 抖动）；内容变化才写，且成功时**不打日志**——
   build script 的 stdout 会被 cargo 缓存重放，每次构建都喊「已更新」只会误导。
   只有「零站点」会打一条 `cargo:warning`，那是根目录推错的信号。

## 清单格式

```text
# filter-manifest v1 crate=<crate 版本> parser=async-graphql-parser-7.2.1 sha256=<正文字节哈希>
<js>␞<path:line>␞<源码片段 sha256>␞<js>␞…
```

`␞` 是 `\u{1e}`；按字节切分，末条也带分隔符。`js` 原样保存（可含换行），所以这份
文件要 `-text -diff`、禁止 EOL 转换。头行 `crate` 取自 `js2rust_predicate::VERSION`，
即依赖解析到的版本；因此 subtree 升级后清单自然换代，不需要人工改头行。

## 确定性

排序按字节、路径统一 `/`、行尾 LF、不含时间戳/主机名/绝对路径。同一棵树在三台机器上
必须生成同一份字节；跨平台抽查一次 sha 即可，日常由 `build.rs` 的写前比对兜底。

## 与 CLI 的关系

CLI 侧只保留参数解析与退出码：

```text
cargo xcheck sites    [--root <dir>] [--exclude <dir>]...   站点清单
cargo xcheck manifest [--root <dir>] [--out <file>]         生成 / 刷新清单（缺省写到 target/）
cargo xcheck report   [--manifest <file>] [--root <dir>]     门禁（不给 --manifest 即跳过「清单」项）
cargo xcheck version                                        工具与编译器版本
```
