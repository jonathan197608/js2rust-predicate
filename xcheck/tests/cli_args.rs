//! 参数面：哪些选项属于哪个子命令、退出码怎么给。
//!
//! 这一层此前是「一套选项所有子命令通用」：`sites --out x` 静默丢掉（不写文件、
//! 退出码 0），`report --out x` 被当成基线清单路径——名字写着 out、行为是 in。

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_cargo-xcheck");

fn run(args: &[&str]) -> Output {
    Command::new(BIN)
        .args(args)
        .output()
        .expect("跑得起 cargo-xcheck")
}

fn code(output: &Output) -> i32 {
    output.status.code().expect("正常退出，无信号")
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).to_string()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).to_string()
}

fn temp_schema(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("cargo-xcheck-cli-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("建临时目录");
    std::fs::write(
        dir.join("q.graphql"),
        "type Q {\n  a: Int @filter(js: \"item.a === 1\")\n}\n",
    )
    .expect("写 schema");
    dir
}

#[test]
fn options_are_scoped_to_their_subcommand() {
    let dir = temp_schema("scope");
    let root = dir.to_string_lossy().to_string();

    // sites 不写文件：给它 --out 必须拒绝，不能静默丢掉
    let out = run(&["sites", "--root", &root, "--out", "x.txt"]);
    assert_eq!(code(&out), 2, "{}", stderr(&out));
    assert!(stderr(&out).contains("不接受 --out"), "{}", stderr(&out));

    // report 只读：--out 的名字是「输出」，不能当成输入用
    let out = run(&["report", "--root", &root, "--out", "x.txt"]);
    assert_eq!(code(&out), 2, "{}", stderr(&out));
    assert!(stderr(&out).contains("不接受 --out"), "{}", stderr(&out));

    // manifest 写文件：只认 --out，--manifest 是 report 的选项
    let out = run(&["manifest", "--root", &root, "--manifest", "x.txt"]);
    assert_eq!(code(&out), 2, "{}", stderr(&out));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn equals_form_is_accepted() {
    let dir = temp_schema("eq");
    let root = dir.to_string_lossy().to_string();
    let arg = format!("--root={root}");
    let out = run(&["report", &arg]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert!(
        stdout(&out).contains("站点 1 / 唯一文本 1"),
        "{}",
        stdout(&out)
    );

    let manifest = format!("--out={}", dir.join("m.txt").display());
    let out = run(&["manifest", &arg, &manifest]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert!(Path::new(&dir.join("m.txt")).exists(), "清单要写出来");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn usage_level_errors_exit_two() {
    assert_eq!(code(&run(&[])), 2, "无子命令");
    assert_eq!(code(&run(&["bogus"])), 2, "未知子命令");
    assert_eq!(code(&run(&["sites", "--root"])), 2, "缺取值");
    assert_eq!(
        code(&run(&["version", "--root", "."])),
        2,
        "version 不接受参数"
    );
    assert_eq!(code(&run(&["--help"])), 0, "--help 是成功");
}

#[test]
fn missing_root_is_a_failure_not_an_empty_pass() {
    let missing = std::env::temp_dir().join(format!("cargo-xcheck-nope-{}", std::process::id()));
    let root = missing.to_string_lossy().to_string();

    // 打错路径时扫出 0 站点，三道门会一起绿——必须先判根目录
    let out = run(&["report", "--root", &root]);
    assert_eq!(code(&out), 1, "{}", stdout(&out));
    assert!(stdout(&out).contains("[FAIL] 根目录"), "{}", stdout(&out));

    let out = run(&["sites", "--root", &root]);
    assert_eq!(code(&out), 1, "{}", stderr(&out));

    // manifest 更不能落盘：0 三元组的清单会让消费方所有谓词变「未登记」
    let target = std::env::temp_dir().join(format!("cargo-xcheck-nope-{}.txt", std::process::id()));
    let out = run(&[
        "manifest",
        "--root",
        &root,
        "--out",
        &target.to_string_lossy(),
    ]);
    assert_eq!(code(&out), 1, "{}", stderr(&out));
    assert!(!target.exists(), "根目录不可用时不写清单");
}
