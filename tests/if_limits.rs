//! 资源上限与健壮性：`if` 的引入让语句可以嵌套，必须保证任何输入都收敛为
//! `Err`，而不是栈溢出/abort。
//!
//! 生产端在 2 MiB 栈的工作线程上编译，这里显式用同样大小的线程跑一遍：
//! 递归深度一旦失控，会先在这里 abort，而不是等到线上。

use js2rust_predicate::{ErrorKind, compile};

/// 在 2 MiB 栈的线程里执行，任何 panic/栈溢出都会让 `join` 失败。
fn in_worker<F: FnOnce() + Send + 'static>(f: F) {
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(f)
        .expect("spawn")
        .join()
        .expect("工作线程不应 panic 或栈溢出");
}

#[test]
fn deeply_nested_if_is_limited() {
    in_worker(|| {
        let mut src = String::from("var f = false\n");
        for _ in 0..200 {
            src.push_str("if (item.a) {\n");
        }
        src.push_str("f = true\n");
        for _ in 0..200 {
            src.push_str("}\n");
        }
        src.push('f');
        let err = compile(&src).expect_err("应触发嵌套上限");
        assert_eq!(err.kind(), ErrorKind::Limit);
    });
}

#[test]
fn long_else_if_chain_is_limited() {
    in_worker(|| {
        let mut src = String::from("var lv = 0\n");
        src.push_str("if (item.n === 0) { lv = 0 }");
        for i in 1..200 {
            src.push_str(&format!(" else if (item.n === {i}) {{ lv = {i} }}"));
        }
        src.push_str("\nlv === 1");
        let err = compile(&src).expect_err("else-if 链同样是嵌套，应触发上限");
        assert_eq!(err.kind(), ErrorKind::Limit);
    });
}

#[test]
fn too_many_statements_is_limited() {
    in_worker(|| {
        let mut src = String::from("var f = false\n");
        for _ in 0..1200 {
            src.push_str("f = false\n");
        }
        src.push('f');
        let err = compile(&src).expect_err("语句数应受节点上限约束");
        assert_eq!(err.kind(), ErrorKind::Limit);
    });
}

#[test]
fn too_many_branch_statements_is_limited() {
    in_worker(|| {
        let mut src = String::from("var f = false\nif (item.a) {\n");
        for _ in 0..1200 {
            src.push_str("f = true\n");
        }
        src.push_str("}\nf");
        let err = compile(&src).expect_err("分支里的语句同样计数");
        assert_eq!(err.kind(), ErrorKind::Limit);
    });
}

#[test]
fn unterminated_block_does_not_hang() {
    for src in [
        "var f = false\nif (item.a) {",
        "var f = false\nif (item.a) {\n  f = true\n",
        "var f = false\nif (item.a) {\n} else if (item.b) {",
        "var f = false\nif (item.a) { f = true } else {",
    ] {
        let err = compile(src).expect_err("未闭合块必须报错");
        assert_eq!(err.kind(), ErrorKind::Syntax, "{src}");
    }
}

#[test]
fn stray_tokens_after_if_are_rejected() {
    // 块语句结束后可以直接跟表达式（JS 合法，不需要分号）：
    let ok = "var f = false\nif (item.a) { f = true } f && item.b";
    compile(ok).expect("块后跟表达式是合法 JS");
    // 但 `if` 本身不产生值，想拿它的结果继续比较必须报错：
    let bad = "var f = false\nif (item.a) { f = true } else { f = false } === true";
    let err = compile(bad).expect_err("if 不产生值");
    assert_eq!(err.kind(), ErrorKind::Syntax, "{bad}");
}

#[test]
fn loops_are_still_refused_at_statement_position() {
    for src in [
        "while (item.a) { item.b === 1 }",
        "for (;;) { item.b === 1 }",
        "do { item.b === 1 } while (item.a)",
        "switch (item.a) { case 1: item.b === 1 }",
        "try { item.b === 1 } catch (e) {}",
    ] {
        let err = compile(src).expect_err("循环/异常控制流必须拒绝");
        assert_eq!(err.kind(), ErrorKind::Unsupported, "{src}");
    }
}

#[test]
fn no_panic_on_random_branch_soup() {
    // 结构化但语义无意义的组合：只要保证不 panic、不静默通过即可。
    in_worker(|| {
        let pieces = [
            "if (item.a) {",
            "} else {",
            "}",
            "var f = false",
            "f = item.b",
            "if",
            "(",
            ")",
            "else",
            "f",
            ";",
        ];
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        for _ in 0..500 {
            let mut src = String::new();
            for _ in 0..12 {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                src.push_str(pieces[(state as usize) % pieces.len()]);
                src.push('\n');
            }
            let _ = compile(&src); // 只要求返回，不 panic
        }
    });
}

#[test]
fn sixteen_slots_is_the_ceiling() {
    // `if` 不额外占槽位：16 个变量 + `.some` 形参就应撞上限。
    let mut src = String::from("var v0 = item.a\n");
    for i in 1..16 {
        src.push_str(&format!("var v{i} = item.a\n"));
    }
    src.push_str("if (v0) { v1 = item.b }\nv0");
    compile(&src).expect("16 个槽位应恰好可用");

    let mut over = String::from("var v0 = item.a\n");
    for i in 1..17 {
        over.push_str(&format!("var v{i} = item.a\n"));
    }
    over.push_str("v0");
    let err = compile(&over).expect_err("第 17 个槽位应触发上限");
    assert_eq!(err.kind(), ErrorKind::Limit);
}
