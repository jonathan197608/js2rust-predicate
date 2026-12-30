//! 扫描 GraphQL 源码里的 `@filter(js: …)` 站点。
//!
//! 关键约定：`js` 参数的文本一律交给 GraphQL 解析器解出（`parse_schema` / `parse_query`），
//! 与消费方运行期同一个版本、同一条解码路径，块字符串缩进与转义不会两边不一致。
//! 本模块只负责“找到指令”和“备好可解析的片段”，不做字符串解码。

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use async_graphql_parser::types::{
    ExecutableDocument, Selection, ServiceDocument, TypeKind, TypeSystemDefinition,
};
use async_graphql_parser::{parse_query, parse_schema};
use async_graphql_value::{ConstValue, Value};

use crate::sha256;

/// 不进入扫描的目录：构建产物与依赖树。
const SKIP_DIRS: &[&str] = &[".git", "target", "vendor", "node_modules", "dist", "build"];
const EXTS: &[&str] = &["go", "js", "mjs", "graphql", "gql"];

#[derive(Debug, Clone)]
pub struct Site {
    /// 相对 root 的路径，`/` 分隔。
    pub path: String,
    /// `@filter(` 所在行（1 起）。
    pub line: usize,
    /// 运行期会拿到的 js 文本。
    pub js: String,
    /// 源码片段（`@filter(` 到配对的 `)`）的 sha256，**行尾已归一成 `\n`**。
    ///
    /// 归一是为了跨平台稳定：同一份内容在 CRLF / LF 检出下必须得到同一个值，
    /// 否则 Windows 开发机与 Linux CI 生成的清单字节不同。
    pub sha: String,
}

impl Site {
    pub fn location(&self) -> String {
        format!("{}:{}", self.path, self.line)
    }

    /// 文本里还留着宿主串的插值/格式化占位，说明谓词仍是运行期拼出来的。
    ///
    /// 三种形态按「会不会拼出不同文本」判：
    ///
    /// - `${` —— 模板插值，字面量里出现同样是动态（`js: "item.code === '${code}'"` 是典型形态）；
    /// - `%s` —— printf 占位，同样不分字面量内外（`js: "item.code === '%s'"`）；
    /// - 裸 `$` —— 只认**字符串字面量之外**且后接标识符首字符的形态（`$jsFilter`）。字面量里的
    ///   `'$100'` / `'US$'` 是静态金额与编码，判成动态会把正确谓词拦在门外。
    pub fn dynamic(&self) -> Option<&'static str> {
        if self.js.contains("${") {
            return Some("${}");
        }
        if self.js.contains("%s") {
            return Some("%s");
        }
        let bytes = self.js.as_bytes();
        let mut i = 0usize;
        let mut quote: Option<u8> = None;
        while i < bytes.len() {
            let byte = bytes[i];
            match quote {
                Some(q) => {
                    if byte == b'\\' {
                        i += 2;
                        continue;
                    }
                    if byte == q {
                        quote = None;
                    }
                }
                None => {
                    if byte == b'\'' || byte == b'"' || byte == b'`' {
                        quote = Some(byte);
                    } else if byte == b'$'
                        && bytes
                            .get(i + 1)
                            .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_')
                    {
                        return Some("$");
                    }
                }
            }
            i += 1;
        }
        None
    }
}

#[derive(Debug)]
pub struct Failure {
    pub path: String,
    pub line: usize,
    pub reason: String,
}

#[derive(Debug, Default)]
pub struct Scan {
    pub sites: Vec<Site>,
    pub failures: Vec<Failure>,
}

impl Scan {
    /// 按 js 文本去重；同文本取字典序最小的站点作代表。
    ///
    /// 先用 `HashMap` 把文本映射到槽位（`O(1)` 查找），再按文本排序输出——
    /// 原来对 `out` 线性扫描找同文本是 `O(n²)`，一万个站点起就能感到慢；
    /// 输出顺序仍只由 `sort_by(js)` 决定，与站点扫描顺序无关，清单可复现。
    pub fn unique(&self) -> Vec<Site> {
        let mut slots: Vec<Site> = Vec::with_capacity(self.sites.len());
        let mut index: HashMap<&str, usize> = HashMap::with_capacity(self.sites.len());
        for site in &self.sites {
            match index.get(site.js.as_str()).copied() {
                Some(i) => {
                    let seen = &mut slots[i];
                    if site.path < seen.path || (site.path == seen.path && site.line < seen.line) {
                        // 整条替换：`sha` 是**该站点源码片段**的哈希，只换 path/line 会让
                        // 位置与指纹来自两个不同站点，拿 sha 回查那一行必然对不上。
                        *seen = site.clone();
                    }
                }
                None => {
                    index.insert(site.js.as_str(), slots.len());
                    slots.push(site.clone());
                }
            }
        }
        slots.sort_by(|a, b| a.js.cmp(&b.js));
        slots
    }
}

/// 扫描 `root` 下全部站点（不额外排除任何目录）。
pub fn scan(root: &Path) -> Scan {
    scan_excluding(root, &[])
}

/// 扫描 `root` 下全部站点，`excludes` 是额外的目录名或相对路径
/// （如 vendored 工具目录），与内置的 `SKIP_DIRS` 叠加。
pub fn scan_excluding(root: &Path, excludes: &[String]) -> Scan {
    let files = source_files(root, excludes);
    scan_files(root, &files)
}

/// 只走目录、不读内容：列出全部候选源文件（已排序）。
///
/// build.rs 侧用它一次拿到「该监视哪些目录」和「该扫哪些文件」，
/// 避免为了 `rerun-if-changed` 再遍历一遍。
pub fn source_files(root: &Path, excludes: &[String]) -> Vec<PathBuf> {
    let mut files = Vec::new();
    collect(root, root, excludes, &mut files);
    files.sort();
    files
}

/// 对已排好序的文件列表做扫描。
pub fn scan_files(root: &Path, files: &[PathBuf]) -> Scan {
    let mut out = Scan::default();
    for file in files {
        scan_file(root, file, &mut out);
    }
    out
}

fn collect(root: &Path, dir: &Path, excludes: &[String], out: &mut Vec<PathBuf>) {
    collect_seen(root, dir, excludes, out, &mut HashSet::new());
}

/// `seen` 里放的是**规范化后的物理目录**：`junction`/软链自环只走一遍。
///
/// 没有这道闸时 `mklink /J a a\self` 这种自环会把同一个文件扫出几十上百条
/// （Windows 撞 MAX_PATH 约 64 层、Linux 撞 4096 层才停），站点计数虚增、
/// 清单里出现一串越来越深的同源路径；指到父目录或盘根的联接更会扫到仓库外。
///
/// 同一目录的多个别名（`sub` 与 `link -> sub`）也只会走一次，所以顺序必须确定：
/// 目录内先按「不是软链」再按名字排，真实目录优先被访问，清单里的路径才不随
/// `read_dir` 的 OS 顺序漂移。
fn collect_seen(
    root: &Path,
    dir: &Path,
    excludes: &[String],
    out: &mut Vec<PathBuf>,
    seen: &mut HashSet<PathBuf>,
) {
    let Ok(real) = fs::canonicalize(dir) else {
        return;
    };
    if !seen.insert(real) {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<(bool, std::ffi::OsString, fs::DirEntry)> = entries
        .flatten()
        .map(|e| {
            let link = e.file_type().map(|t| t.is_symlink()).unwrap_or(true);
            (link, e.file_name(), e)
        })
        .collect();
    // 软链排在同名真实目录之后：真实目录先占位，别名随后被 `seen` 挡掉。
    // 软链标记与文件名各算一次再排序：比较函数里反复 `file_type()` 是多余的系统调用。
    entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    for (_, _, entry) in entries {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            if SKIP_DIRS.contains(&name.as_str()) || excluded(root, &path, excludes) {
                continue;
            }
            collect_seen(root, &path, excludes, out, seen);
        } else if let Some(ext) = path.extension().and_then(|e| e.to_str())
            && EXTS.contains(&ext)
        {
            out.push(path);
        }
    }
}

/// 目录名或相对路径命中排除项即跳过。
///
/// 两处归一，都是「写对了但没生效」的常见形态：`corpus/`（带尾部分隔符）与
/// 绝对路径（`--exclude D:\repo\corpus`）。此前一律按字面比对，静默放过——
/// 排除项不生效意味着被排除的树会被一起扫描与判红，而调用方以为自己已经排掉了。
fn excluded(root: &Path, path: &Path, excludes: &[String]) -> bool {
    if excludes.is_empty() {
        return false;
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let rel = path
        .strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/");
    excludes.iter().any(|pattern| {
        let pattern = normalized_exclude(root, pattern);
        pattern == name.as_ref() || pattern == rel
    })
}

/// 排除项归一：去掉尾部的 `/`、`\`；绝对路径转成相对 root 的 `/` 分隔形式。
fn normalized_exclude(root: &Path, pattern: &str) -> String {
    let trimmed = pattern.trim_end_matches(['/', '\\']);
    let candidate = Path::new(if trimmed.is_empty() { pattern } else { trimmed });
    if candidate.is_absolute() {
        return candidate
            .strip_prefix(root)
            .unwrap_or(candidate)
            .to_string_lossy()
            .replace('\\', "/");
    }
    trimmed.replace('\\', "/")
}

fn scan_file(root: &Path, path: &Path, out: &mut Scan) {
    let rel = path
        .strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/");
    let Ok(text) = fs::read_to_string(path) else {
        // 读不出 UTF-8 就无法断言「这个文件里没有站点」。静默跳过等于漏扫：
        // 清单少一条、门禁照常 OK，最难发现。所以记失败，让构建红出来。
        out.failures.push(Failure {
            path: rel,
            line: 1,
            reason: "文件不是合法 UTF-8，无法扫描（先转码或加入 --exclude）".to_string(),
        });
        return;
    };

    // 注释区间先算一次：`@filter` 出现在注释里（不管是行首注释还是行尾注释、
    // 块注释里不带 `*` 的正文）都不是站点。逐命中回扫一行既慢又不准。
    let comments = comment_ranges(&text);

    let mut from = 0usize;
    while let Some(at) = text[from..].find("@filter") {
        let start = from + at;
        from = start + "@filter".len();
        let Some(line) = line_at(&text, start) else {
            continue;
        };
        // 指令定义（`directive @filter(js: String!, …) on FIELD`）不是站点
        if preceded_by_keyword(&text, start, "directive") {
            continue;
        }
        // 注释里举例说明 `@filter(js:)` 也不是站点
        if in_comment(&comments, start) {
            continue;
        }
        let Some(open) = directive_open(&text, start) else {
            continue;
        };
        let Some(end) = directive_end(&text, open) else {
            out.failures.push(Failure {
                path: rel.clone(),
                line,
                reason: "`@filter(` 的括号没有闭合".to_string(),
            });
            continue;
        };
        let snippet = &text[start..=end];
        // 非 js 形态的 filter（`eq(...)`、`has(<占位>)` 等）不是本工具的对象
        if !has_js_argument(snippet) {
            continue;
        }
        match decode(snippet) {
            Ok(Some(js)) if js.contains(crate::SEP) => out.failures.push(Failure {
                path: rel.clone(),
                line,
                // 清单正文是 `<js>\x1e<location>\x1e<sha>\x1e` 的三元组流，消费方按
                // `\x1e` 切段。一条含 `\u001E` 的 js 会让其后所有三元组整体错位，
                // 运行期查表一律落空、影子门禁整批静默失效——比直接红更贵。
                // GraphQL 的 `\u001E` 转义与 Go 宿主串里的同名转义都能写出来，故在此判死。
                reason: "js 文本含记录分隔符 U+001E，会切开清单三元组（请改用其它字符）"
                    .to_string(),
            }),
            Ok(Some(js)) => out.sites.push(Site {
                path: rel.clone(),
                line,
                js,
                sha: sha256::hex(normalized_line_endings(snippet).as_bytes()),
            }),
            Ok(None) => {}
            Err(reason) => out.failures.push(Failure {
                path: rel.clone(),
                line,
                reason,
            }),
        }
    }
}

fn line_at(text: &str, index: usize) -> Option<usize> {
    text.is_char_boundary(index)
        .then(|| text[..index].bytes().filter(|b| *b == b'\n').count() + 1)
}

/// 算片段指纹前把行尾归一成 `\n`。
///
/// `SHA` 取的是源码片段，而片段里有换行：同一份内容在 CRLF 与 LF 两种检出下
/// （Windows 开发机 `core.autocrlf=true`、Linux CI 默认）算出的 sha 不同，清单正文
/// 与首行指纹跟着不同——`report --manifest` 会假红，消费方拿 `FILTER_MANIFEST_SHA256`
/// 当缓存键也会跨平台失效。`js` 文本本来就被解析器按行尾归一过（CRLF 与 LF 解出同一段
/// 文本），指纹没理由不归一。
fn normalized_line_endings(text: &str) -> std::borrow::Cow<'_, str> {
    if text.contains('\r') {
        std::borrow::Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        std::borrow::Cow::Borrowed(text)
    }
}

/// `@filter(...)` 的参数里是否有顶层 `js:` 形参。
fn has_js_argument(snippet: &str) -> bool {
    let bytes = snippet.as_bytes();
    let mut depth = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                let next = if bytes[i..].starts_with(b"\"\"\"") {
                    skip_block_string(bytes, i)
                } else {
                    skip_string(bytes, i)
                };
                match next {
                    Some(next) => {
                        i = next;
                        continue;
                    }
                    None => return false,
                }
            }
            b'(' | b'[' | b'{' => {
                depth += 1;
                i += 1;
                continue;
            }
            b')' | b']' | b'}' => {
                depth = depth.saturating_sub(1);
                i += 1;
                continue;
            }
            _ => {}
        }
        if depth == 1 && bytes[i].is_ascii_alphabetic() {
            let word_start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &snippet[word_start..i];
            let mut j = i;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if word == "js" && bytes.get(j) == Some(&b':') {
                return true;
            }
            continue;
        }
        i += 1;
    }
    false
}

/// `@filter` 前面（跳过空白）是不是指定的关键字。
fn preceded_by_keyword(text: &str, at: usize, keyword: &str) -> bool {
    let head = &text[..at];
    let trimmed = head.trim_end();
    trimmed
        .strip_suffix(keyword)
        .is_some_and(|rest| !rest.ends_with(|c: char| c.is_alphanumeric() || c == '_'))
}

/// 源码里的注释区间（`//`→行尾、`/*`→`*/`、行首 `#`→行尾），升序不重叠。
///
/// 只看「`@filter` 是否落在注释里」需要精确区间：`x := 1 // @filter(js: …)` 与块注释
/// 里不带 `*` 的正文都是注释，但整行并不以注释符开头。字符串字面量里的 `//` 不是注释，
/// 所以扫描先认引号（`'` `"` `` ` `` 与 `"""`），引号内的内容一律按文本跳过。
///
/// 已知近似：模板字面量里 `${...}` 内层再套反引号时会提前收尾，正则 `/a\/b/` 里的
/// `/` 也不识别——两者在谓词里都不出现，宁可少判注释（多扫一个站点）也不误判。
fn comment_ranges(text: &str) -> Vec<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut out: Vec<(usize, usize)> = Vec::new();
    let mut i = 0usize;
    // 当前行到 i 之前是否只有空白：只给 `#` 用（GraphQL 行首注释 / shebang），
    // 避免把 JS 私有字段 `this.#x` 当成注释。
    let mut line_only_space = true;
    while i < bytes.len() {
        match bytes[i] {
            b' ' | b'\t' | b'\r' => i += 1,
            b'\n' => {
                line_only_space = true;
                i += 1;
            }
            b'\'' | b'"' | b'`' => {
                i = skip_quoted(bytes, i);
                line_only_space = false;
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                let end = line_end(text, i);
                out.push((i, end));
                i = end;
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                let end = text[i + 2..]
                    .find("*/")
                    .map_or(bytes.len(), |k| i + 2 + k + 2);
                out.push((i, end));
                i = end;
                line_only_space = false;
            }
            b'#' if line_only_space => {
                let end = line_end(text, i);
                out.push((i, end));
                i = end;
            }
            _ => {
                i += 1;
                line_only_space = false;
            }
        }
    }
    out
}

/// 行尾位置（不含换行符）。
fn line_end(text: &str, from: usize) -> usize {
    text[from..].find('\n').map_or(text.len(), |k| from + k)
}

/// 跳过引号串，返回结束引号之后的位置；未闭合则返回文本末尾。
fn skip_quoted(bytes: &[u8], start: usize) -> usize {
    let quote = bytes[start];
    if quote == b'"' && bytes[start..].starts_with(b"\"\"\"") {
        return skip_block_string(bytes, start).unwrap_or(bytes.len());
    }
    let mut i = start + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b if b == quote => return i + 1,
            _ => i += 1,
        }
    }
    bytes.len()
}

/// `pos` 是否落在某个注释区间里（区间已按起点升序）。
fn in_comment(ranges: &[(usize, usize)], pos: usize) -> bool {
    match ranges.binary_search_by(|&(start, _)| start.cmp(&pos)) {
        Ok(_) => true,
        Err(0) => false,
        Err(idx) => ranges[idx - 1].1 > pos,
    }
}

/// `@filter` 之后允许空白，返回 `(` 的位置。
fn directive_open(text: &str, at: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut i = at + "@filter".len();
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    (bytes.get(i) == Some(&b'(')).then_some(i)
}

/// 从 `(` 起找配对的 `)`，跳过普通串与块字符串。
fn directive_end(text: &str, open: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut i = open;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                if bytes[i..].starts_with(b"\"\"\"") {
                    i = skip_block_string(bytes, i)?;
                } else {
                    i = skip_string(bytes, i)?;
                }
                continue;
            }
            b'#' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// 返回普通字符串结束引号之后的位置。
fn skip_string(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' => return Some(i + 1),
            _ => i += 1,
        }
    }
    None
}

/// 返回块字符串结束 `"""` 之后的位置。
fn skip_block_string(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start + 3;
    while i + 2 < bytes.len() {
        if bytes[i..].starts_with(b"\\\"\"\"") {
            i += 4;
            continue;
        }
        if bytes[i..].starts_with(b"\"\"\"") {
            return Some(i + 3);
        }
        i += 1;
    }
    None
}

/// 把 `@filter(...)` 套进最小类型定义交给解析器，取出 `js` 参数。
fn decode(snippet: &str) -> Result<Option<String>, String> {
    match parse_js(snippet) {
        Ok(js) => Ok(js),
        Err(first) => {
            // Go 双引号串里的 SDL 是二级转义：先还原宿主层再试一次
            let unescaped = unescape_host(snippet);
            if unescaped == snippet {
                return Err(format!("解析失败：{first}"));
            }
            parse_js(&unescaped)
                .map_err(|second| format!("解析失败：{first}（按宿主转义还原后仍失败：{second}）"))
        }
    }
}

fn parse_js(snippet: &str) -> Result<Option<String>, String> {
    // 同一份指令可能躺在 schema（类型定义）里，也可能躺在可执行文档（查询）里，
    // 两种上下文都试：`params: $var` 只有可执行文档的语法允许
    let mut errors = Vec::new();

    match parse_schema(format!("type __XC {{ __a: Int {snippet} }}")) {
        Ok(doc) => {
            if let Some(js) = schema_js(&doc)? {
                return Ok(Some(js));
            }
        }
        Err(err) => errors.push(format!("类型定义上下文：{err}")),
    }
    match parse_query(format!("query __XC {{ __a {snippet} }}")) {
        Ok(doc) => {
            if let Some(js) = query_js(&doc)? {
                return Ok(Some(js));
            }
        }
        Err(err) => errors.push(format!("查询上下文：{err}")),
    }
    if errors.len() == 2 {
        Err(format!("解析失败：{}", errors.join("；")))
    } else {
        Ok(None)
    }
}

fn schema_js(doc: &ServiceDocument) -> Result<Option<String>, String> {
    for definition in &doc.definitions {
        let TypeSystemDefinition::Type(ty) = definition else {
            continue;
        };
        let TypeKind::Object(object) = &ty.node.kind else {
            continue;
        };
        for field in &object.fields {
            for directive in &field.node.directives {
                if directive.node.name.node.as_str() != "filter" {
                    continue;
                }
                for (name, value) in &directive.node.arguments {
                    if name.node.as_str() != "js" {
                        continue;
                    }
                    return match &value.node {
                        ConstValue::String(js) => Ok(Some(js.clone())),
                        other => Err(format!("`js` 必须是字符串字面量，实际是 {}", shape(other))),
                    };
                }
            }
        }
    }
    Ok(None)
}

fn query_js(doc: &ExecutableDocument) -> Result<Option<String>, String> {
    for (_name, op) in doc.operations.iter() {
        for selection in &op.node.selection_set.node.items {
            let Selection::Field(field) = &selection.node else {
                continue;
            };
            for directive in &field.node.directives {
                if directive.node.name.node.as_str() != "filter" {
                    continue;
                }
                for (name, value) in &directive.node.arguments {
                    if name.node.as_str() != "js" {
                        continue;
                    }
                    return match &value.node {
                        Value::String(js) => Ok(Some(js.clone())),
                        other => Err(format!(
                            "`js` 必须是字符串字面量，实际是 {}",
                            query_shape(other)
                        )),
                    };
                }
            }
        }
    }
    Ok(None)
}

fn query_shape(value: &Value) -> &'static str {
    match value {
        Value::Variable(_) => "变量",
        Value::Null => "null",
        Value::Number(_) => "数字",
        Value::String(_) => "字符串",
        Value::Boolean(_) => "布尔",
        Value::Binary(_) => "二进制",
        Value::Enum(_) => "枚举",
        Value::List(_) => "列表",
        Value::Object(_) => "对象",
    }
}

fn shape(value: &ConstValue) -> &'static str {
    match value {
        ConstValue::Null => "null",
        ConstValue::Number(_) => "数字",
        ConstValue::String(_) => "字符串",
        ConstValue::Boolean(_) => "布尔",
        ConstValue::Binary(_) => "二进制",
        ConstValue::Enum(_) => "枚举",
        ConstValue::List(_) => "列表",
        ConstValue::Object(_) => "对象",
    }
}

/// Go/JS 双引号宿主串的转义还原（只处理会出现在 SDL 里的几种）。
fn unescape_host(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('"') => out.push('"'),
            Some('\\') => out.push('\\'),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(src: &str) -> Option<String> {
        decode(src).ok().flatten()
    }

    #[test]
    fn plain_string_argument() {
        assert_eq!(
            one("@filter(js:\"item.enable===true\", params: \"p\")").as_deref(),
            Some("item.enable===true")
        );
    }

    #[test]
    fn block_string_is_dedented_like_runtime() {
        let text = one(
            "@filter(js: \"\"\"\n    const a = item.a === 1\n    a\n    \"\"\", params: \"p\")",
        )
        .expect("应能解析");
        assert_eq!(text, "const a = item.a === 1\na");
    }

    #[test]
    fn escaped_block_quotes_survive() {
        // 与运行期同一个解析器：`\"""` 原样保留（7.2.1 的 block_string_value 不做还原）
        let text = one("@filter(js: \"\"\"a \\\"\"\" b\"\"\")").expect("应能解析");
        assert!(text.contains("a "), "{text:?}");
    }

    #[test]
    fn host_escaped_snippet_falls_back() {
        let text = one("@filter(js: \\\"item.a === 1\\\")").expect("应能按宿主转义还原");
        assert_eq!(text, "item.a === 1");
    }

    #[test]
    fn non_literal_js_is_an_error() {
        // 类型系统里的指令参数只能是常量，`$js` 这类变量在 SDL 里本就不合法
        let err = decode("@filter(js: $js)").unwrap_err();
        assert!(err.contains("解析失败"), "{err}");
    }

    #[test]
    fn directive_definition_is_not_a_site() {
        assert!(preceded_by_keyword(
            "directive @filter(js: String!)",
            10,
            "directive"
        ));
        assert!(!preceded_by_keyword("x @filter(js: \"1\")", 2, "directive"));
    }

    #[test]
    fn comment_ranges_cover_line_block_and_hash() {
        let text = "var a = 1 // tail\n/*\nno star\n*/\n# hash\nvar b = \"// not a comment\"\nvar c = /x/.test(y)\n";
        let ranges = comment_ranges(text);
        let at = |needle: &str| text.find(needle).expect("测试串含该片段");
        assert!(in_comment(&ranges, at("tail")), "{ranges:?}");
        assert!(in_comment(&ranges, at("no star")), "{ranges:?}");
        assert!(in_comment(&ranges, at("hash")), "{ranges:?}");
        assert!(!in_comment(&ranges, at("not a comment")), "{ranges:?}");
        assert!(!in_comment(&ranges, at("/x/")), "{ranges:?}");

        // 行尾注释与「块注释正文不吃 `*`」这两种，此前都被当成站点
        let trailing = "x := 1 // 旧写法 @filter(js: \"a\") 已废弃\n";
        let r = comment_ranges(trailing);
        assert!(in_comment(
            &r,
            trailing.find("@filter").expect("含 @filter")
        ));
        let block = "/*\n示例：\n@filter(js: \"/x/.test(a)\")\n*/\n";
        let r = comment_ranges(block);
        assert!(in_comment(&r, block.find("@filter").expect("含 @filter")));
    }

    #[test]
    fn sha_is_stable_across_line_endings() {
        // 同一份内容在 CRLF / LF 检出下必须解出同一段 js、算出同一个 sha：
        // 否则 Windows 开发机与 Linux CI 生成的清单字节不同，`report --manifest` 假红，
        // 消费方拿 FILTER_MANIFEST_SHA256 做缓存键也会跨平台失效
        let snippet_lf = "@filter(js: \"\"\"\n    var x = item.a\n    !!(x === 1)\n  \"\"\")";
        let snippet_crlf = snippet_lf.replace('\n', "\r\n");
        let a = one(snippet_lf).expect("LF 能解析");
        let b = one(&snippet_crlf).expect("CRLF 能解析");
        assert_eq!(a, b, "js 文本必须相同");
        assert_eq!(a, "var x = item.a\n!!(x === 1)", "{a:?}");

        let lf = "type Q {\n  a: Int @filter(js: \"\"\"\n    var x = item.a\n    !!(x === 1)\n  \"\"\")\n}\n";
        let crlf = lf.replace('\n', "\r\n");
        let dir = std::env::temp_dir().join(format!("xcheck-core-crlf-{}", std::process::id()));
        let run = |body: &str| {
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("建目录");
            fs::write(dir.join("q.graphql"), body).expect("写文件");
            let scan = scan(&dir);
            assert!(scan.failures.is_empty(), "{:?}", scan.failures);
            scan.sites[0].clone()
        };
        let s_lf = run(lf);
        let s_crlf = run(crlf.as_str());
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(s_lf.js, s_crlf.js, "js 相同");
        assert_eq!(s_lf.sha, s_crlf.sha, "sha 必须与行尾无关");

        let manifest_lf = crate::manifest_text(&[s_lf]);
        let manifest_crlf = crate::manifest_text(&[s_crlf]);
        assert_eq!(manifest_lf, manifest_crlf, "整份清单也要一致");
    }

    #[test]
    fn excludes_accept_trailing_separator_and_absolute_path() {
        // 「写对了但没生效」的两种常见形态：`corpus/` 与绝对路径
        let dir = std::env::temp_dir().join(format!("xcheck-core-excl-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let corpus = dir.join("corpus");
        fs::create_dir_all(&corpus).expect("建目录");
        let schema = "type Q {\n  a: Int @filter(js: \"item.a === 1\")\n}\n";
        fs::write(dir.join("q.graphql"), schema).expect("写根下 schema");
        fs::write(corpus.join("c.graphql"), schema).expect("写排除目录下 schema");

        let count = |excludes: &[String]| scan_excluding(&dir, excludes).sites.len();
        assert_eq!(count(&[]), 2, "不排除时两个站点都在");
        for pattern in [
            "corpus".to_string(),
            "corpus/".to_string(),
            "corpus\\".to_string(),
            corpus.to_string_lossy().into_owned(),
            format!("{}/", corpus.to_string_lossy()),
        ] {
            assert_eq!(
                count(std::slice::from_ref(&pattern)),
                1,
                "排除项 {pattern:?} 必须生效"
            );
        }
        // 相对路径（含子目录）同样按 `/` 归一后比对
        let deep = dir.join("tools/vendored");
        fs::create_dir_all(&deep).expect("建目录");
        fs::write(deep.join("t.graphql"), schema).expect("写 schema");
        assert_eq!(count(&[]), 3, "此时共三个站点");
        assert_eq!(count(&["tools/vendored".to_string()]), 2, "相对路径排除");
        assert_eq!(count(&["vendored/".to_string()]), 2, "目录名排除");
        assert_eq!(
            count(&["tools/vendored/".to_string()]),
            2,
            "相对路径带尾分隔符"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn dynamic_detection_keeps_static_dollar_literals() {
        let site = |js: &str| Site {
            path: "x".into(),
            line: 1,
            js: js.into(),
            sha: String::new(),
        };
        // 字面量里的 `$` 是金额/编码，不是占位
        assert_eq!(site("item.code === '$100'").dynamic(), None);
        assert_eq!(site("item.code === 'US$'").dynamic(), None);
        assert_eq!(site("item.s.includes('$')").dynamic(), None);
        // 真正的三种动态形态
        assert_eq!(site("item.code === '${code}'").dynamic(), Some("${}"));
        assert_eq!(site("item.code === '%s'").dynamic(), Some("%s"));
        assert_eq!(site("item.code === $jsFilter").dynamic(), Some("$"));
    }

    #[cfg(unix)]
    #[test]
    fn symlink_cycle_and_alias_are_walked_once() {
        let dir = std::env::temp_dir().join(format!("xcheck-core-cycle-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("a")).expect("建目录");
        fs::write(
            dir.join("a/q.graphql"),
            "type Q {\n  a: Int @filter(js: \"item.a === 1\")\n}\n",
        )
        .expect("写文件");
        // 自环：a/self -> 仓库根；别名：a/link -> a
        std::os::unix::fs::symlink(&dir, dir.join("a/self")).expect("建自环");
        std::os::unix::fs::symlink(dir.join("a"), dir.join("a/link")).expect("建别名");

        let files = source_files(&dir, &[]);
        assert_eq!(files.len(), 1, "{files:?}");
        assert!(files[0].ends_with("a/q.graphql"), "{files:?}");
        let scan = scan(&dir);
        assert_eq!(
            scan.sites.len(),
            1,
            "同一物理目录只能走一次：{:?}",
            scan.sites.iter().map(|s| &s.path).collect::<Vec<_>>()
        );
        assert!(scan.failures.is_empty(), "{:?}", scan.failures);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unique_keeps_location_and_sha_from_one_site() {
        let scan = Scan {
            sites: vec![
                Site {
                    path: "b.go".into(),
                    line: 9,
                    js: "same".into(),
                    sha: "SHAB".into(),
                },
                Site {
                    path: "a.go".into(),
                    line: 1,
                    js: "same".into(),
                    sha: "SHAA".into(),
                },
            ],
            failures: Vec::new(),
        };
        let unique = scan.unique();
        assert_eq!(unique.len(), 1);
        assert_eq!(
            (
                unique[0].path.as_str(),
                unique[0].line,
                unique[0].sha.as_str()
            ),
            ("a.go", 1, "SHAA"),
            "代表站点整条替换，位置与 sha 必须同源"
        );
    }

    #[test]
    fn scan_skips_comments_and_reports_bad_utf8() {
        let dir = std::env::temp_dir().join(format!("xcheck-core-scan-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("建临时目录");
        fs::write(
            dir.join("a.go"),
            "var x = 1 // 旧写法 @filter(js: \"item.a === 1\") 已废弃\n",
        )
        .expect("写 go");
        fs::write(
            dir.join("b.graphql"),
            "/*\n示例：\n@filter(js: \"/x/.test(item.a)\")\n*/\n",
        )
        .expect("写注释");
        fs::write(
            dir.join("c.graphql"),
            "type Q {\n  a: Int @filter(js: \"item.a === 1\")\n}\n",
        )
        .expect("写 schema");
        fs::write(dir.join("d.graphql"), [0xffu8, 0xfe, b'a']).expect("写坏编码");

        let scan = scan(&dir);
        assert_eq!(
            scan.sites.len(),
            1,
            "注释里的示例不是站点：{:?}",
            scan.sites
        );
        assert!(scan.sites[0].path.ends_with("c.graphql"));
        assert_eq!(scan.failures.len(), 1, "{:?}", scan.failures);
        assert!(scan.failures[0].path.ends_with("d.graphql"));
        assert!(
            scan.failures[0].reason.contains("UTF-8"),
            "{:?}",
            scan.failures
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn record_separator_in_js_is_a_hard_failure() {
        // 清单正文按 `\x1e` 切三元组，含分隔符的 js 会把其后所有记录挤错位：
        // 运行期查表落空、影子门禁整批静默失效。GraphQL 的 `\u001E` 转义就能写出来，
        // 所以必须在扫描期红，而不是把一条坏清单写进 OUT_DIR。
        let dir = std::env::temp_dir().join(format!("xcheck-core-sep-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("建临时目录");
        fs::write(
            dir.join("sep.graphql"),
            "type Q {\n  a: Int @filter(js: \"item.a === '\\u001e'\")\n  b: Int @filter(js: \"item.b === 2\")\n}\n",
        )
        .expect("写 schema");

        let scan = scan(&dir);
        assert_eq!(
            scan.sites.len(),
            1,
            "只有干净的那条进站点：{:?}",
            scan.sites
        );
        assert!(scan.sites[0].js.contains("item.b"), "{:?}", scan.sites);
        assert_eq!(scan.failures.len(), 1, "{:?}", scan.failures);
        assert_eq!(scan.failures[0].line, 2, "{:?}", scan.failures);
        assert!(
            scan.failures[0].reason.contains("U+001E"),
            "{:?}",
            scan.failures
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unique_matches_the_naive_scan_on_a_large_set() {
        // 3000 站点、250 种文本、路径与行号交错重复：哈希去重必须与原来
        // 「线性扫描找同文本」逐字段一致（代表站点 = 该文本的字典序最小位置）。
        let mut sites = Vec::new();
        for i in 0..3000usize {
            sites.push(Site {
                path: format!("d{}/f{}.graphql", i % 7, i % 37),
                line: i % 11 + 1,
                js: format!("item.a === {}", i % 250),
                sha: format!("{i:064}"),
            });
        }
        let scan = Scan {
            sites,
            failures: Vec::new(),
        };
        let fast = scan.unique();
        let naive = naive_unique(&scan.sites);
        assert_eq!(fast.len(), naive.len());
        assert_eq!(fast.len(), 250);
        for (a, b) in fast.iter().zip(naive.iter()) {
            assert_eq!(
                (&a.js, &a.path, a.line, &a.sha),
                (&b.js, &b.path, b.line, &b.sha)
            );
        }
    }

    /// 改造前的 `O(n²)` 实现，只作对照基准。
    fn naive_unique(sites: &[Site]) -> Vec<Site> {
        let mut out: Vec<Site> = Vec::new();
        for site in sites {
            match out.iter_mut().find(|seen| seen.js == site.js) {
                Some(seen) => {
                    if site.path < seen.path || (site.path == seen.path && site.line < seen.line) {
                        *seen = site.clone();
                    }
                }
                None => out.push(site.clone()),
            }
        }
        out.sort_by(|a, b| a.js.cmp(&b.js));
        out
    }

    #[test]
    fn non_js_filter_forms_are_ignored() {
        assert!(!has_js_argument("@filter(eq(\"a\", \"b\"))"));
        assert!(!has_js_argument("@filter(has(<妥投时间>))"));
        assert!(has_js_argument("@filter(js: \"1\")"));
        assert!(has_js_argument("@filter(params: \"p\", js: \"a) js: b\")"));
    }

    #[test]
    fn directives_without_js_are_ignored() {
        assert_eq!(one("@filter(eq(\"a\", \"b\"))"), None);
    }

    #[test]
    fn matching_paren_skips_strings() {
        let text = "@filter(js:\"a) b\", params: \"x)\")";
        assert!(text.ends_with(')'));
        assert_eq!(decode(text).ok().flatten().as_deref(), Some("a) b"));
    }

    #[test]
    fn dynamic_interpolation_is_detected() {
        let site = Site {
            path: "x".into(),
            line: 1,
            js: "item.code === '${code}'".into(),
            sha: String::new(),
        };
        assert_eq!(site.dynamic(), Some("${}"));
    }
}
