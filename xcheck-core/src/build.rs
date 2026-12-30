//! `build.rs` 支持：一句话把清单生成到 `$OUT_DIR`。
//!
//! ```rust,ignore
//! // consumer build.rs
//! fn main() {
//!     xcheck_core::build::emit();
//! }
//! ```
//!
//! 生成后消费方这样内联（`OUT_DIR` 只对被编译包自身可见，故 build.rs 与
//! `include_str!` 必须在同一个包里）：
//!
//! ```rust,ignore
//! const MANIFEST: &str = include_str!(concat!(env!("OUT_DIR"), "/filter_manifest.txt"));
//! const SHA: &str = env!("FILTER_MANIFEST_SHA256");   // 打进启动日志用
//! ```
//!
//! 这一层负责四件事，缺一件清单就会陈旧或不可复现：
//!
//! 1. **根目录推导**：从 `CARGO_MANIFEST_DIR` 向上找最近的 `[workspace]`，
//!    而不是硬编码 `..`（包本身是 workspace 根时也成立）。
//! 2. **`rerun-if-changed`**：按顶层源码目录声明监视。声明了任意一条之后，
//!    cargo 不再按「包内任意文件」自动重跑，漏一条就会跑旧清单。
//! 3. **写前比对**：内容不变不落盘，避免 mtime 抖动引发下游无谓重编。
//! 4. **指纹外带**：`cargo:rustc-env=FILTER_MANIFEST_SHA256=…`，二进制里能自证。

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use js2rust_predicate::ErrorKind;

use crate::{manifest_text, scan, sha256};

/// 生成的文件名（相对 `OUT_DIR`）。
pub const FILE_NAME: &str = "filter_manifest.txt";

/// 写进编译环境的指纹变量名。
pub const SHA_ENV: &str = "FILTER_MANIFEST_SHA256";

/// 一句话：按 cargo 环境变量推导根目录与输出路径，扫描、生成、声明监视。
///
/// 失败即 `panic`——构建脚本里没有比「门禁静默失效」更贵的处理方式。
pub fn emit() {
    finish(Options::new().and_then(|options| options.run()));
}

/// 一句话 + 定制：只改需要改的项。
///
/// ```rust,ignore
/// xcheck_core::build::emit_with(|options| options.exclude("tools").compile_check(false));
/// ```
pub fn emit_with(configure: impl FnOnce(Options) -> Options) {
    finish(Options::new().and_then(|options| configure(options).run()));
}

fn finish(result: Result<Summary, String>) {
    if let Err(err) = result {
        panic!("filter 清单生成失败：\n{err}");
    }
}

/// 生成结果，`emit` 之外（比如测试里）想看计数与指纹时用。
#[derive(Debug, Clone)]
pub struct Summary {
    /// 落盘路径。
    pub path: PathBuf,
    /// 站点数（未去重）。
    pub sites: usize,
    /// 唯一文本数。
    pub texts: usize,
    /// 清单全文的 sha256（与头行 `sha256=` 同义，但覆盖整份文件）。
    pub sha256: String,
    /// 本次是否真的写了文件。
    pub changed: bool,
}

/// 生成参数。缺省值全部从 cargo 环境变量推导，正常情况下不需要动。
#[derive(Debug, Clone)]
pub struct Options {
    root: PathBuf,
    out: PathBuf,
    excludes: Vec<String>,
    compile_check: bool,
    sha_env: Option<String>,
}

impl Options {
    /// 从 `CARGO_MANIFEST_DIR` / `OUT_DIR` 推导缺省参数。
    pub fn new() -> Result<Self, String> {
        let manifest_dir = std::env::var_os("CARGO_MANIFEST_DIR")
            .ok_or("缺少 CARGO_MANIFEST_DIR，本函数只能在 build.rs 里调用")?;
        let out_dir =
            std::env::var_os("OUT_DIR").ok_or("缺少 OUT_DIR，本函数只能在 build.rs 里调用")?;
        let manifest_dir = PathBuf::from(manifest_dir);
        Ok(Self::at(
            workspace_root(&manifest_dir),
            PathBuf::from(out_dir).join(FILE_NAME),
        ))
    }

    /// 直接给定根目录与输出路径（不经 cargo 环境变量）：测试、自定义入口用这个。
    pub fn at(root: impl Into<PathBuf>, out: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            out: out.into(),
            excludes: Vec::new(),
            compile_check: true,
            sha_env: Some(SHA_ENV.to_string()),
        }
    }

    /// 扫描根目录，缺省为最近的 workspace 根。
    pub fn root(mut self, root: impl Into<PathBuf>) -> Self {
        self.root = root.into();
        self
    }

    /// 输出路径，缺省 `$OUT_DIR/filter_manifest.txt`。
    pub fn out(mut self, out: impl Into<PathBuf>) -> Self {
        self.out = out.into();
        self
    }

    /// 额外排除的目录名或相对路径，可重复调用。
    pub fn exclude(mut self, dir: impl Into<String>) -> Self {
        self.excludes.push(dir.into());
        self
    }

    /// 是否在生成前逐条试编译（缺省开）。关掉就只剩解析与去重。
    pub fn compile_check(mut self, on: bool) -> Self {
        self.compile_check = on;
        self
    }

    /// 指纹变量名；`None` 表示不注入。
    pub fn sha_env(mut self, key: Option<impl Into<String>>) -> Self {
        self.sha_env = key.map(Into::into);
        self
    }

    /// 执行：声明监视 → 扫描 → 校验 → 渲染 → 写盘 → 注入指纹。
    pub fn run(&self) -> Result<Summary, String> {
        let files = scan::source_files(&self.root, &self.excludes);

        for path in watch_paths(&self.root, &files) {
            println!("cargo:rerun-if-changed={}", path.display());
        }
        // 成员列表可能变（新增包、锁文件重解析），一并盯住
        for name in ["Cargo.toml", "Cargo.lock"] {
            let path = self.root.join(name);
            if path.is_file() {
                println!("cargo:rerun-if-changed={}", path.display());
            }
        }
        // 产物本身也盯上：`$OUT_DIR` 里的清单被外部清掉（磁盘清理、缓存恢复、
        // 只删 out 目录）时，cargo 的脚本指纹仍然「新鲜」，不会重跑——于是
        // `include_str!` 每轮都报「找不到文件」，只能 `cargo clean` 才恢复。
        // 声明后 cargo 发现产物缺失就重跑脚本，自愈。写入发生在本次运行的
        // 指纹快照之前，且内容不变不落盘，因此不会自激成每轮重跑。
        println!("cargo:rerun-if-changed={}", self.out.display());

        let scanned = scan::scan_files(&self.root, &files);
        if !scanned.failures.is_empty() {
            let mut detail = String::new();
            for failure in &scanned.failures {
                detail.push_str(&format!(
                    "  {}:{} {}\n",
                    failure.path, failure.line, failure.reason
                ));
            }
            return Err(format!(
                "{} 个站点的 `js` 文本解析失败（先修源码，禁止绕过）：\n{detail}",
                scanned.failures.len()
            ));
        }

        // 动态文本进清单 = 一条运行期永远拼不出来的文本，影子列恒为「不可用」。
        // `report` 拦它，build.rs 这条路径同样要拦：否则本地 `cargo build` 会静默
        // 把它写进 `OUT_DIR`，只有 CI 那一步才知道，正是「门禁静默失效」。
        let dynamic: Vec<&scan::Site> = scanned
            .sites
            .iter()
            .filter(|site| site.dynamic().is_some())
            .collect();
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

        let unique = scanned.unique();
        if self.compile_check {
            // 两类错误都要失败：`Unsupported` 是契约外语法，其余是 js 自己写错。
            let mut refused = Vec::new();
            for site in &unique {
                if let Err(err) = js2rust_predicate::compile(&site.js) {
                    let hint = if err.kind() == ErrorKind::Unsupported {
                        "契约外语法"
                    } else {
                        "源码写错"
                    };
                    refused.push(format!("  {hint}：{}  {err}", site.location()));
                }
            }
            if !refused.is_empty() {
                return Err(format!(
                    "{} 条唯一文本编译不通过（`契约外语法` 改写成受支持的写法，或等上游扩容后\
                     升级版本；`源码写错` 直接改 @filter 里的 js）：\n{}",
                    refused.len(),
                    refused.join("\n")
                ));
            }
        }

        let text = manifest_text(&unique);
        let digest = sha256::hex(text.as_bytes());
        let changed = fs::read(&self.out).ok().as_deref() != Some(text.as_bytes());
        if changed {
            if let Some(parent) = self.out.parent() {
                fs::create_dir_all(parent)
                    .map_err(|err| format!("创建 {} 失败：{err}", parent.display()))?;
            }
            fs::write(&self.out, text.as_bytes())
                .map_err(|err| format!("写入 {} 失败：{err}", self.out.display()))?;
        }
        // 成功一律安静：build script 的 stdout 会被 cargo 缓存重放，
        // 每次构建都打一行「已更新」只会误导。零站点才是需要预警的异常。
        if scanned.sites.is_empty() {
            println!(
                "cargo:warning=filter 清单为空：{} 下没有 `@filter(js:` 站点（根目录推错？）",
                self.root.display()
            );
        }
        if let Some(key) = &self.sha_env {
            println!("cargo:rustc-env={key}={digest}");
        }

        Ok(Summary {
            path: self.out.clone(),
            sites: scanned.sites.len(),
            texts: unique.len(),
            sha256: digest,
            changed,
        })
    }
}

/// 向上找最近的带 `[workspace]` 的 `Cargo.toml`；找不到就用起点。
fn workspace_root(start: &Path) -> PathBuf {
    let mut dir = start.to_path_buf();
    loop {
        let manifest = dir.join("Cargo.toml");
        if let Ok(text) = fs::read_to_string(&manifest)
            && text.contains("[workspace]")
        {
            return dir;
        }
        match dir.parent() {
            Some(parent) => dir = parent.to_path_buf(),
            None => return start.to_path_buf(),
        }
    }
}

/// 监视路径：源码文件所在的**顶层目录**（目录递归生效，新增文件也能捕获）。
///
/// 直接躺在根目录下的散文件只盯文件本身——盯根目录会把 `target/` 一起算进去，
/// 每次构建都重跑。
fn watch_paths(root: &Path, files: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = BTreeSet::new();
    for file in files {
        let rel = file.strip_prefix(root).unwrap_or(file);
        match rel.components().count() {
            0 | 1 => {
                out.insert(file.clone());
            }
            _ => {
                if let Some(first) = rel.components().next() {
                    out.insert(root.join(first.as_os_str()));
                }
            }
        }
    }
    out.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_is_deterministic_and_writes_once() {
        let dir = std::env::temp_dir().join(format!("xcheck-core-run-{}", std::process::id()));
        let schema = dir.join("schema");
        fs::create_dir_all(&schema).expect("建临时目录");
        fs::write(
            schema.join("a.graphql"),
            "type Q {\n  a: Int @filter(js: \"item.a === 1\")\n  b: Int @filter(js: \"item.a === 1\")\n}\n",
        )
        .expect("写 schema");
        let out = dir.join("out/filter_manifest.txt");

        let options = Options::at(&dir, &out);
        let first = options.run().expect("首次生成");
        assert!(first.changed, "首次必须落盘");
        assert_eq!((first.sites, first.texts), (2, 1), "两站点同文本应去重");

        let second = options.run().expect("二次生成");
        assert!(!second.changed, "内容相同不应重写");
        assert_eq!(first.sha256, second.sha256, "同一棵树必须字节一致");

        let text = fs::read_to_string(&out).expect("读回清单");
        assert!(text.starts_with("# filter-manifest v1 crate="), "{text}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unparsable_site_fails_loudly() {
        let dir = std::env::temp_dir().join(format!("xcheck-core-bad-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("建临时目录");
        fs::write(
            dir.join("bad.graphql"),
            "type Q {\n  a: Int @filter(js: ${filter})\n}\n",
        )
        .expect("写 schema");

        let err = Options::at(&dir, dir.join("out.txt"))
            .run()
            .expect_err("动态文本必须失败");
        assert!(err.contains("bad.graphql"), "错误要带位置：{err}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn dynamic_text_fails_before_writing_the_manifest() {
        let dir = std::env::temp_dir().join(format!("xcheck-core-dyn-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("建临时目录");
        fs::write(
            dir.join("dyn.graphql"),
            "type Q {\n  a: Int @filter(js: \"item.a === '${x}'\")\n}\n",
        )
        .expect("写 schema");
        let out = dir.join("out.txt");

        let err = Options::at(&dir, &out)
            .run()
            .expect_err("动态文本必须让构建失败");
        assert!(err.contains("动态文本"), "{err}");
        assert!(err.contains("dyn.graphql"), "错误要带位置：{err}");
        assert!(!out.exists(), "失败时不得落盘");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn syntax_error_is_not_mistaken_for_unsupported() {
        // `item.a ===` 是源码写错（Syntax），此前被当成「上游待补语法」放过
        let dir = std::env::temp_dir().join(format!("xcheck-core-syn-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("建临时目录");
        fs::write(
            dir.join("syn.graphql"),
            "type Q {\n  a: Int @filter(js: \"item.a ===\")\n}\n",
        )
        .expect("写 schema");

        let err = Options::at(&dir, dir.join("out.txt"))
            .run()
            .expect_err("语法错误必须让构建失败");
        assert!(err.contains("源码写错"), "{err}");
        assert!(err.contains("syn.graphql"), "错误要带位置：{err}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn watch_uses_top_level_dirs_and_loose_files() {
        let root = Path::new("/repo");
        let files = vec![
            PathBuf::from("/repo/gql/src/a.graphql"),
            PathBuf::from("/repo/gql/src/deep/b.rs"),
            PathBuf::from("/repo/graph/c.go"),
            PathBuf::from("/repo/ipc_main.go"),
        ];
        let watched = watch_paths(root, &files);
        assert_eq!(
            watched,
            vec![
                PathBuf::from("/repo/gql"),
                PathBuf::from("/repo/graph"),
                PathBuf::from("/repo/ipc_main.go"),
            ],
            "顶层目录去重排序；根下散文件只盯自身"
        );
    }

    #[test]
    fn workspace_root_walks_up_to_workspace_table() {
        let dir = std::env::temp_dir().join(format!("xcheck-core-ws-{}", std::process::id()));
        let inner = dir.join("pkg/src");
        fs::create_dir_all(&inner).expect("建临时目录");
        fs::write(dir.join("Cargo.toml"), "[workspace]\nmembers = []\n").expect("写 workspace");
        fs::write(dir.join("pkg/Cargo.toml"), "[package]\nname = \"pkg\"\n").expect("写包");

        assert_eq!(workspace_root(&inner), dir, "应从子包向上找到 workspace 根");
        let _ = fs::remove_dir_all(&dir);
    }
}
