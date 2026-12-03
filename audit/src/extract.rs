//! 样本提取：扫仓库里 `@filter(...)` 的 `js:` 实参。
//!
//! 只看文件文本，不做 GraphQL 解析——`@filter` 在 SDL 与客户端文档里都是
//! `js: "..."` 或 `js: """..."""` 两种写法，文本扫描足够，且不挑文件类型
//! （要求里 `@filter` 同时出现在 `.graphql`、`.js`、`.go`、`.rs` 里）。

use std::fs;
use std::path::{Path, PathBuf};

/// 一条样本。
pub struct Entry {
    /// 序号（与文件名一致）
    pub idx: usize,
    /// `相对路径:行号`
    pub origin: String,
    /// 表达式原文
    pub expr: String,
}

const SKIP_DIRS: [&str; 6] = [".git", "node_modules", "target", "build", "dist", ".idea"];
const EXTS: [&str; 5] = ["graphql", "js", "go", "rs", "ts"];

/// 扫描仓库，按出现顺序返回样本。
pub fn scan(repo: &Path) -> Vec<Entry> {
    let mut files = Vec::new();
    walk(repo, &mut files);
    files.sort();

    let mut out = Vec::new();
    for f in files {
        let Ok(text) = fs::read_to_string(&f) else {
            continue;
        };
        let rel = f
            .strip_prefix(repo)
            .unwrap_or(&f)
            .to_string_lossy()
            .into_owned();
        for (expr, line) in extract_from(&text) {
            out.push(Entry {
                idx: out.len() + 1,
                origin: format!("{rel}:{line}"),
                expr,
            });
        }
    }
    out
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if p.is_dir() {
            if !SKIP_DIRS.contains(&name.as_str()) {
                walk(&p, out);
            }
        } else if let Some(ext) = p.extension().map(|s| s.to_string_lossy().into_owned())
            && EXTS.contains(&ext.as_str())
        {
            out.push(p);
        }
    }
}

/// 从一个文件的文本里抠出所有 `@filter` 的 `js:` 实参，附所在行号。
fn extract_from(text: &str) -> Vec<(String, usize)> {
    let mut found = Vec::new();
    let mut i = 0;
    while let Some(pos) = text[i..].find("@filter") {
        let start = i + pos;
        let line = text[..start].bytes().filter(|b| *b == b'\n').count() + 1;
        // 往后找 js: 实参
        let rest = &text[start..];
        // 按字符边界截断：`@filter` 后面最多看 4000 字符
        let limit = rest
            .char_indices()
            .nth(4000)
            .map(|(i, _)| i)
            .unwrap_or(rest.len());
        let head = &rest[..limit];
        if let Some(jsat) = find_js_key(head)
            && let Some((expr, _)) = parse_arg_value(&head[jsat..])
            && !expr.trim().is_empty()
        {
            found.push((expr, line));
        }
        i = start + 7;
    }
    found
}

/// `js` 键的位置（要求前面是 `js`，后面是 `:`）。
fn find_js_key(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let mut i = 0;
    while i + 2 < b.len() {
        if &b[i..i + 2] == b"js" {
            let prev_ok = i == 0 || !is_ident(b[i - 1]);
            let mut j = i + 2;
            while j < b.len() && (b[j] == b' ' || b[j] == b'\t') {
                j += 1;
            }
            if prev_ok && j < b.len() && b[j] == b':' {
                return Some(j + 1);
            }
        }
        i += 1;
    }
    None
}

fn is_ident(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c == b'"'
}

/// 解析 `js:` 之后的值：`"..."` 或 `"""..."""`。
fn parse_arg_value(s: &str) -> Option<(String, usize)> {
    let s = s.trim_start();
    if let Some(body) = s.strip_prefix("\"\"\"") {
        let end = body.find("\"\"\"")?;
        return Some((body[..end].trim().to_string(), end + 6));
    }
    let body = s.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = body.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' => {
                let (_, n) = chars.next()?;
                match n {
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    '\\' => out.push('\\'),
                    '"' => out.push('"'),
                    '\'' => out.push('\''),
                    'u' => {
                        let mut hex = String::new();
                        for _ in 0..4 {
                            let (_, h) = chars.next()?;
                            hex.push(h);
                        }
                        let v = u32::from_str_radix(&hex, 16).ok()?;
                        out.push(char::from_u32(v).unwrap_or('\u{fffd}'));
                    }
                    other => {
                        out.push('\\');
                        out.push(other);
                    }
                }
            }
            '"' => return Some((out, i + 2)),
            other => out.push(other),
        }
    }
    None
}

/// 写盘：`<out>/<idx>.js`，首行 `// 起源`，便于人工定位。
pub fn dump(entries: &[Entry], out: &Path) {
    let _ = fs::create_dir_all(out);
    for e in entries {
        let p = out.join(format!("{:03}.js", e.idx));
        let body = format!("// {}\n{}\n", e.origin, e.expr);
        let _ = fs::write(p, body);
    }
    let manifest: String = entries
        .iter()
        .map(|e| format!("{:03}\t{}\n", e.idx, e.origin))
        .collect();
    let _ = fs::write(out.join("manifest.tsv"), manifest);
}
