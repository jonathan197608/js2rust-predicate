//! `xcheck` 的库本体：扫描 → 去重 → 出清单 → 门禁。
//!
//! 两个使用面共用同一份实现，不允许出现第二份：
//!
//! - **CLI**：`xcheck/`（包名 `cargo-xcheck`）提供 `cargo xcheck sites|manifest|report`；
//! - **build.rs**：[`build::emit`] 一句话把清单生成到 `$OUT_DIR`，消费方 `include_str!` 内联。
//!
//! 全部逻辑不碰数据库、JS 运行时或 Node；解码只走 `async-graphql-parser`，
//! 与消费方运行期同一条路径。

pub mod build;
pub mod scan;
mod sha256;

use std::fs;
use std::path::Path;

use js2rust_predicate::ErrorKind;

pub use scan::{Failure, Scan, Site};

/// 清单里的记录分隔符（`\u{1e}`，按字节切分，禁 trim）。
pub const SEP: char = '\u{1e}';

/// 解码所用的 GraphQL 解析器版本；必须与消费方运行期一致，否则文本会差字节。
pub const PARSER: &str = "async-graphql-parser-7.2.1";

/// 清单正文（不含首行元数据）：`<js>␞<site>␞<sha>␞` 三元组，末尾带分隔符。
///
/// 正文单写出去就是个坏清单——消费方先 `split_once('\n')` 扔首行，再按三元组切，
/// 缺首行的文件会被当成「正文为空」，所有谓词一起静默消失。**新代码请用 [`manifest_text`]。**
///
/// 但这里**必须保持 `pub`**（用 `#[doc(hidden)]` 从文档里藏起来）：`cargo-xcheck` 0.1.22 与
/// 0.1.23 的 `lib.rs` 都 re-export 了它，而它们对 `xcheck-core` 的依赖写的是 `"0.1"`。
/// 一旦这里收回私有，`cargo install cargo-xcheck --version 0.1.23`（不带 `--locked`，默认行为）
/// 会解析到新版 core 并直接 `E0603` 编译失败——0.1.x 内「只允许兼容性变更」的承诺随之作废。
#[doc(hidden)]
pub fn manifest_body(unique: &[Site]) -> String {
    let mut body = String::new();
    for site in unique {
        body.push_str(&site.js);
        body.push(SEP);
        body.push_str(&site.location());
        body.push(SEP);
        body.push_str(&site.sha);
        body.push(SEP);
    }
    body
}

/// 工具与所链接编译器的版本：确认装的是哪一版，避免拿旧二进制判新源码。
pub fn version() -> String {
    format!(
        "xcheck-core {} · js2rust-predicate {} · {}",
        env!("CARGO_PKG_VERSION"),
        js2rust_predicate::VERSION,
        PARSER
    )
}

/// 完整清单文本：首行记 crate/parser/正文指纹，之后是正文。
pub fn manifest_text(unique: &[Site]) -> String {
    let body = manifest_body(unique);
    format!(
        "# filter-manifest v1 crate={} parser={} sha256={}\n{body}",
        js2rust_predicate::VERSION,
        PARSER,
        sha256::hex(body.as_bytes())
    )
}

/// 站点里仍是运行期拼串的（`${}` / `%s` / 裸 `$var`）。
pub fn dynamic_sites(scan: &Scan) -> Vec<&Site> {
    scan.sites
        .iter()
        .filter(|site| site.dynamic().is_some())
        .collect()
}

/// 一条编译不通过的唯一文本：位置、归类（契约外 / 源码写错）、原始错误。
#[derive(Debug)]
pub struct Refusal<'a> {
    /// 代表站点（`路径:行`）。
    pub site: &'a Site,
    /// 「契约外语法」或「源码写错」。
    pub hint: &'static str,
    /// 编译器的原始错误文本。
    pub error: String,
}

/// 编译不通过的唯一文本：`Unsupported` 归「契约外语法」，其余归「源码写错」。
///
/// 两类**都算失败**：`Unsupported` 要改写谓词或等上游扩容，`Syntax`/`Limit`/`Type`
/// 直接改 `@filter` 里的 js。只拦前者等于放一条运行期必然编不过的文本进清单。
pub fn compile_refusals(unique: &[Site]) -> Vec<Refusal<'_>> {
    unique
        .iter()
        .filter_map(|site| match js2rust_predicate::compile(&site.js) {
            Ok(_) => None,
            Err(err) => Some(Refusal {
                site,
                hint: if err.kind() == ErrorKind::Unsupported {
                    "契约外语法"
                } else {
                    "源码写错"
                },
                error: err.to_string(),
            }),
        })
        .collect()
}

/// 生成清单前的统一门：解析失败 / 动态文本 / 编译不通过，任一命中即 `Err`（原因带位置）。
///
/// `report`、`build::Options::run`、`cargo xcheck manifest` 三条路径共用这一处判断。
/// 分开写的时候 `manifest` 子命令漏掉了「动态文本」与「编译」两项：`report` 判红、
/// `build.rs` 拒写，而命令行**照样把一条运行期永远拼不出来的谓词写进清单**，
/// 消费方影子列从此恒为「不可用」——门禁越弱的地方恰恰是造产物的那一处。
///
/// `Ok` 返回去重后的站点（`manifest_text` 的输入）。
pub fn gate(scan: &Scan, compile_check: bool) -> Result<Vec<Site>, String> {
    if !scan.failures.is_empty() {
        let mut detail = String::new();
        for failure in &scan.failures {
            detail.push_str(&format!(
                "  {}:{} {}\n",
                failure.path, failure.line, failure.reason
            ));
        }
        return Err(format!(
            "{} 个站点的 `js` 文本解析失败（先修源码，禁止绕过）：\n{detail}",
            scan.failures.len()
        ));
    }

    let dynamic = dynamic_sites(scan);
    if !dynamic.is_empty() {
        let mut detail = String::new();
        for site in dynamic.iter().take(10) {
            detail.push_str(&format!(
                "  {} 含 {}\n",
                site.location(),
                site.dynamic().unwrap_or("?")
            ));
        }
        return Err(format!(
            "{} 个站点仍是动态文本（运行期拼接的谓词不能进清单，值应走 `params`）：\n{detail}",
            dynamic.len()
        ));
    }

    let unique = scan.unique();
    if compile_check {
        let refused = compile_refusals(&unique);
        if !refused.is_empty() {
            let mut detail = String::new();
            for refusal in &refused {
                detail.push_str(&format!(
                    "  {}：{}  {}\n",
                    refusal.hint,
                    refusal.site.location(),
                    refusal.error
                ));
            }
            return Err(format!(
                "{} 条唯一文本编译不通过（`契约外语法` 改写成受支持的写法，或等上游扩容后\
                 升级版本；`源码写错` 直接改 @filter 里的 js）：\n{}",
                refused.len(),
                detail
            ));
        }
    }
    Ok(unique)
}

/// 门禁：任一检查不通过返回 `false`（调用方据此设置退出码）。
///
/// `manifest` 为 `None` 时跳过「清单」项并打 `[SKIP]`：清单改由 build.rs 生成后，
/// 仓库里不再有可比的基线文件，这一项只在显式给了文件时才有意义。
pub fn report(root: &Path, manifest: Option<&Path>) -> bool {
    report_excluding(root, manifest, &[])
}

/// 根目录不可用时的说明（不存在、或不是目录）。
///
/// 扫描到 0 个站点时三道门全绿——路径打错一个字母和「这个仓库真的没有谓词」在输出上
/// 一模一样，而前者会让 CI 在最该拦的地方放行。`--root` 由调用方传入（脚本里是变量），
/// 打错、为空、指向文件都是现实里会发生的。
pub fn root_problem(root: &Path) -> Option<String> {
    match fs::metadata(root) {
        Ok(meta) if meta.is_dir() => None,
        Ok(_) => Some(format!("{} 不是目录", root.display())),
        Err(err) => Some(format!("{} 不可访问：{err}", root.display())),
    }
}

/// 同 [`report`]，额外的目录排除项（如 vendored 工具目录）。
pub fn report_excluding(root: &Path, manifest: Option<&Path>, excludes: &[String]) -> bool {
    println!("       版本 {}", version());
    if let Some(problem) = root_problem(root) {
        println!("[FAIL] 根目录：{problem}");
        return false;
    }
    let scan = scan::scan_excluding(root, excludes);
    let unique = scan.unique();
    let mut ok = true;

    ok &= check("解析", scan.failures.is_empty(), || {
        for failure in &scan.failures {
            eprintln!("  {}:{} {}", failure.path, failure.line, failure.reason);
        }
        format!("{} 个站点解析失败", scan.failures.len())
    });

    let dynamic = dynamic_sites(&scan);
    ok &= check("动态文本", dynamic.is_empty(), || {
        for site in dynamic.iter().take(10) {
            let form = site.dynamic().unwrap_or("?");
            eprintln!("  {} 含 {form}", site.location());
        }
        format!("{} 个站点仍是动态文本", dynamic.len())
    });

    println!(
        "       站点 {} / 唯一文本 {}",
        scan.sites.len(),
        unique.len()
    );
    if scan.sites.is_empty() {
        // 不是失败（仓库可以真的还没写谓词），但路径与排除项配错时也是这个形状，必须提一句
        println!("[WARN] 扫到 0 个站点：确认 --root 与 --exclude 是否指对地方");
    }

    // 与 `gate` 同一批判断：`Unsupported` 是契约外的语法（这条 js 要么改写成受支持的
    // 写法，要么等上游扩容后升级版本），`Syntax`/`Limit`/`Type` 是 `@filter` 里的 js
    // 自己写错。只拦前者等于放一条运行期必然编不过的文本进清单——门禁盖章通过，
    // 影子列恒为「不可用」。
    let refused = compile_refusals(&unique);
    ok &= check("编译", refused.is_empty(), || {
        for refusal in refused.iter().take(20) {
            eprintln!(
                "  {}  [{}] {}",
                refusal.site.location(),
                refusal.hint,
                refusal.error
            );
        }
        format!("{}/{} 条编译不通过", refused.len(), unique.len())
    });

    let expected = manifest_text(&unique);
    match manifest {
        Some(path) => {
            let actual = fs::read(path).ok();
            ok &= check(
                "清单",
                actual.as_deref() == Some(expected.as_bytes()),
                || match &actual {
                    Some(bytes) => {
                        let drift = diff_hint(expected.as_bytes(), bytes);
                        format!("{} 与重新生成的内容不一致（{drift}）", path.display())
                    }
                    None => format!("{} 不存在，先跑 `cargo xcheck manifest`", path.display()),
                },
            );
        }
        None => println!("[SKIP] 清单（未给 --manifest；清单现在由 build.rs 生成到 OUT_DIR）"),
    }

    ok
}

/// 失败时才求值细节，成功行不带噪声。
fn check(name: &str, passed: bool, detail: impl FnOnce() -> String) -> bool {
    if passed {
        println!("[OK]   {name}");
    } else {
        println!("[FAIL] {name}：{}", detail());
    }
    passed
}

/// 首个不同字节的位置，便于定位漂移。
fn diff_hint(expected: &[u8], actual: &[u8]) -> String {
    let common = expected.len().min(actual.len());
    for i in 0..common {
        if expected[i] != actual[i] {
            return format!(
                "首个差异在字节 {i}，期望 {} 实得 {}",
                expected[i], actual[i]
            );
        }
    }
    match expected.len().cmp(&actual.len()) {
        std::cmp::Ordering::Equal => "长度相同但内容不同".to_string(),
        std::cmp::Ordering::Less => format!("清单多处 {} 字节", actual.len() - expected.len()),
        std::cmp::Ordering::Greater => format!("清单少 {} 字节", expected.len() - actual.len()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_version_tracks_compiler_version() {
        // 同一仓库一起发版，版本号必须同步，否则「装的哪一版」又说不清
        assert_eq!(env!("CARGO_PKG_VERSION"), js2rust_predicate::VERSION);
    }

    #[test]
    fn version_reports_tool_and_compiler() {
        let v = version();
        assert!(v.contains(env!("CARGO_PKG_VERSION")), "{v}");
        assert!(v.contains(js2rust_predicate::VERSION), "{v}");
        assert!(v.contains(PARSER), "{v}");
    }

    #[test]
    fn manifest_header_is_stable() {
        let text = manifest_text(&[]);
        let head = text.lines().next().unwrap_or_default();
        assert!(head.starts_with("# filter-manifest v1 crate="), "{head}");
        assert!(head.contains(PARSER), "{head}");
        // 空清单：头行 + 正文空，sha256 是空字节的摘要
        assert!(
            head.ends_with(&sha256::hex(b"")),
            "空正文摘要应为空串 sha：{head}"
        );
    }

    /// 从 `Cargo.lock` 正文里取某个包的版本（`[[package]]` 块内的 `name` / `version`）。
    ///
    /// 只在测试里用：`PARSER` 是手写常量，它的唯一真相在锁文件里。
    fn locked_version(lock: &str, want: &str) -> Option<String> {
        let mut name: Option<&str> = None;
        for line in lock.lines() {
            let line = line.trim();
            if line == "[[package]]" {
                name = None;
                continue;
            }
            if let Some(rest) = line.strip_prefix("name = \"") {
                name = Some(rest.trim_end_matches('"'));
                continue;
            }
            if let Some(rest) = line.strip_prefix("version = \"")
                && name == Some(want)
            {
                return Some(rest.trim_end_matches('"').to_string());
            }
        }
        None
    }

    #[test]
    fn locked_version_reads_package_blocks() {
        let lock = "\
version = 4

[[package]]
name = \"async-graphql-parser-derive\"
version = \"9.9.9\"

[[package]]
name = \"async-graphql-parser\"
version = \"7.2.1\"
dependencies = [\"x\"]
";
        assert_eq!(
            locked_version(lock, "async-graphql-parser").as_deref(),
            Some("7.2.1"),
            "不能把同前缀的 derive 包当成主体"
        );
        assert_eq!(locked_version(lock, "nope"), None);
        // 行尾带 CR 的锁文件（Windows 检出）也要能读
        let crlf = lock.replace('\n', "\r\n");
        assert_eq!(
            locked_version(&crlf, "async-graphql-parser").as_deref(),
            Some("7.2.1")
        );
    }

    #[test]
    fn parser_constant_matches_lockfile() {
        // 头行 `parser=async-graphql-parser-7.2.1` 是手抄的；依赖一升级，头行就撒谎，
        // 跨版本清单的字节也对不上。真相在锁文件里，这里读出来对一遍。
        let Some(workspace) = Path::new(env!("CARGO_MANIFEST_DIR")).parent() else {
            return;
        };
        let lock = workspace.join("Cargo.lock");
        let Ok(text) = fs::read_to_string(&lock) else {
            // 发布包（cargo package / docs.rs）里没有工作区锁文件，跳过
            return;
        };
        match locked_version(&text, "async-graphql-parser") {
            Some(version) => assert_eq!(
                PARSER,
                format!("async-graphql-parser-{version}"),
                "PARSER 是手写常量，依赖升级后必须同步"
            ),
            None => panic!(
                "工作区锁文件里找不到 async-graphql-parser：{}",
                lock.display()
            ),
        }
    }

    /// 建一个临时目录，写一份 `q.graphql`，扫出来交给门。
    fn gate_on(name: &str, schema: &str) -> (Result<Vec<Site>, String>, Scan) {
        let dir =
            std::env::temp_dir().join(format!("xcheck-core-gate-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("建临时目录");
        fs::write(dir.join("q.graphql"), schema).expect("写 schema");
        let scan = scan::scan(&dir);
        let _ = fs::remove_dir_all(&dir);
        (gate(&scan, true), scan)
    }

    #[test]
    fn root_problem_distinguishes_bad_root_from_empty_tree() {
        // 路径打错和「真的没有谓词」在扫描结果上一模一样（0 站点），必须能分辨
        let missing =
            std::env::temp_dir().join(format!("xcheck-core-missing-{}", std::process::id()));
        assert!(root_problem(&missing).is_some(), "不存在的目录要报出来");

        let dir = std::env::temp_dir().join(format!("xcheck-core-empty-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("建临时目录");
        assert_eq!(root_problem(&dir), None, "存在的目录不算问题");

        let file = dir.join("a.txt");
        fs::write(&file, b"").expect("写文件");
        assert!(root_problem(&file).is_some(), "指向文件要报出来");
        let _ = fs::remove_dir_all(&dir);

        // 三道路径都据此变红：report 直接 false；CLI 的 sites / manifest 由 dummy 检查
        assert!(
            !report_excluding(&missing, None, &[]),
            "根目录不可用不能算通过"
        );
    }

    #[test]
    fn gate_refuses_dynamic_text() {
        // `cargo xcheck manifest` 此前只查解析失败，这条路径等于放行
        let (result, scan) = gate_on(
            "dyn",
            "type Q {\n  a: Int @filter(js: \"item.code === '${code}'\")\n}\n",
        );
        assert_eq!(scan.sites.len(), 1, "解析本身是成功的：{:?}", scan.failures);
        let err = result.expect_err("动态文本必须被门拦住");
        assert!(err.contains("动态文本"), "{err}");
        assert!(err.contains("q.graphql:2"), "原因要带位置：{err}");
    }

    #[test]
    fn gate_refuses_source_errors_but_keeps_reasons_apart() {
        let (result, _) = gate_on("syn", "type Q {\n  a: Int @filter(js: \"item.a ===\")\n}\n");
        let err = result.expect_err("源码写错必须被门拦住");
        assert!(err.contains("源码写错"), "{err}");
        let (result, _) = gate_on(
            "unsup",
            "type Q {\n  a: Int @filter(js: \"item.a ** 2 === 1\")\n}\n",
        );
        let err = result.expect_err("契约外语法必须被门拦住");
        assert!(err.contains("契约外语法"), "{err}");
    }

    #[test]
    fn gate_passes_clean_schema_and_dedupes() {
        let (result, scan) = gate_on(
            "ok",
            "type Q {\n  a: Int @filter(js: \"item.a === 1\")\n  b: Int @filter(js: \"item.a === 1\")\n}\n",
        );
        let unique = result.expect("干净 schema 必须过门");
        assert_eq!(scan.sites.len(), 2, "两个站点");
        assert_eq!(unique.len(), 1, "同一文本去重成一条");
        assert_eq!(unique[0].js, "item.a === 1");
    }
}
