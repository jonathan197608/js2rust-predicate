//! 样本一致性冒烟工具：把目录里每个文件当一条表达式编译，按失败原因分类。
//!
//! 跑法：`cargo run --release --example corpus_check -- <dir>`
//! 样本本身不入库，只在本地跑。

use std::collections::BTreeMap;
use std::path::PathBuf;

use js2rust_predicate::compile;

fn main() {
    let dir = std::env::args().nth(1).expect("用法: corpus_check <dir>");
    let mut entries: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("读目录")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    entries.sort();

    let mut ok = 0usize;
    let mut fail: BTreeMap<String, Vec<String>> = BTreeMap::new();

    for path in entries {
        let src = std::fs::read_to_string(&path).unwrap_or_default();
        match compile(&src) {
            Ok(_) => ok += 1,
            Err(e) => {
                let label = format!("{:?}｜{}", e.kind(), e);
                fail.entry(label).or_default().push(
                    path.file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                );
            }
        }
    }

    let total = ok + fail.values().map(Vec::len).sum::<usize>();
    println!("总计 {total} 条：通过 {ok}，失败 {}", total - ok);
    for (label, files) in &fail {
        println!("\n[{} 条] {label}", files.len());
        println!(
            "    例: {}",
            files.iter().take(3).cloned().collect::<Vec<_>>().join(", ")
        );
    }
}
