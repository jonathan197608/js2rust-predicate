//! 外部视角（js2rust 那样按 path 依赖）验证检查 API：诊断、计划、命名、空值扫描。
//!
//! 这里的链取自 znpt_graphql `@filter` 语料里的真实形态，字段名按业务语料公开
//! 部分（`status.status_id`、`detail.logistics_company`、`myself`）保留。

use js2rust_predicate::chain::{self, Chain, Code, IndexTy, SegType, Segment, Severity, Step};
use js2rust_predicate::nulls::{self, NullMode};

fn seg(name: &'static str, ty: SegType<'static>, optional: bool) -> Segment<'static> {
    Segment::field(name, ty, optional)
}

#[test]
fn status_id_chain_has_no_diagnostics() {
    // `item.status.status_id !== 0`：status 与 status_id 都定型为必有值
    let segs = [
        seg("status", SegType::Present, false),
        seg("status_id", SegType::Present, false),
    ];
    let p = chain::plan(&Chain::item(&segs));
    assert_eq!(
        p.steps(),
        &[Step::Field("status"), Step::Field("status_id")]
    );
    assert!(!p.returns_option());
    assert!(p.diagnostics().is_empty());
}

#[test]
fn myself_optional_chain_matches_corpus_shape() {
    // 语料里 `item.myself?.xxx` 出现 57 次、裸 `item.myself` 4 次：
    // 前者合法，后者一旦 myself 定型为 Option 就必须报错
    let segs = [
        seg("myself", SegType::Optional, false),
        seg("name", SegType::Present, true),
    ];
    assert!(chain::plan(&Chain::item(&segs)).diagnostics().is_empty());

    let bare = [
        seg("myself", SegType::Optional, false),
        seg("name", SegType::Present, false),
    ];
    let p = chain::plan(&Chain::item(&bare));
    assert_eq!(p.diagnostics().len(), 1);
    assert_eq!(p.diagnostics()[0].code(), Code::NonOptOnOptional);
    assert_eq!(p.diagnostics()[0].code_str(), "E_NONOPT_ON_OPTIONAL");
}

#[test]
fn optional_map_lookup_keeps_option() {
    let segs = [
        seg("tags", SegType::Map("string"), false),
        Segment::var_index("k", IndexTy::I64, SegType::Present, false),
    ];
    let p = chain::plan(&Chain::item(&segs));
    assert!(p.diagnostics().is_empty());
    assert!(p.returns_option());
    assert_eq!(p.steps()[1], Step::VarIndex(IndexTy::I64));
}

#[test]
fn names_for_corpus_chains_are_stable() {
    let status = [
        seg("status", SegType::Present, false),
        seg("status_id", SegType::Present, false),
    ];
    let detail = [
        seg("detail", SegType::Optional, false),
        seg("logistics_company", SegType::Optional, true),
    ];
    let detail_bare = [
        seg("detail", SegType::Present, false),
        seg("logistics_company", SegType::Present, false),
    ];
    let chains = [
        Chain::item(&status),
        Chain::item(&detail),
        Chain::item(&detail_bare),
    ];

    let names = chain::assign_names(&chains).expect("命名不冲突");
    assert_eq!(names[0].fn_name(), "status_status_id");
    assert_eq!(names[0].js_path(), "item.status.status_id");
    assert_eq!(names[1].fn_name(), "detail_logistics_company");
    // 与 `a.b` / `a_b` 同形的冲突会拿到 `__2`
    assert_eq!(names[2].fn_name(), "detail_logistics_company__2");
    assert_eq!(names[2].js_path(), "item.detail.logistics_company");
}

#[test]
fn duplicate_chains_share_one_function() {
    let a = [
        seg("status", SegType::Present, false),
        seg("status_id", SegType::Present, false),
    ];
    let b = [
        seg("status", SegType::Present, false),
        seg("status_id", SegType::Present, false),
    ];
    let names = chain::assign_names(&[Chain::item(&a), Chain::item(&b)]).expect("命名不冲突");
    assert_eq!(names[0].fn_name(), names[1].fn_name());
}

#[test]
fn null_semantics_scan_on_corpus_predicate() {
    // 语料里真实的写法：清一色宽松比较，合并模型下不应报错
    let src =
        "item.status.status_id !== 0 && item.status.status_id !== 1 && params?.shop_id != null";
    let diags = nulls::check(src, NullMode::Merge).expect("可扫描");
    assert!(diags.is_empty());

    // 混进一个严格判别就必须拦下来
    let bad = "item.status.status_id === null";
    let diags = nulls::check(bad, NullMode::Merge).expect("可扫描");
    assert_eq!(diags.len(), 1);
    assert_eq!(diags[0].code(), Code::NullStrict);
    assert_eq!(diags[0].severity(), Severity::Error);
    assert_eq!(diags[0].offset(), Some(22));
}

#[test]
fn jsdoc_map_detection_feeds_seg_type() {
    // codegen 侧的实际流程：先解析 JSDoc，再建段
    let map = chain::jsdoc_map("Object.<string, string>")
        .expect("合法")
        .expect("是字典");
    let segs = [
        seg("tags", SegType::Map(map.value()), false),
        Segment::var_index("k", IndexTy::I64, SegType::Present, false),
    ];
    assert!(chain::plan(&Chain::item(&segs)).diagnostics().is_empty());

    let mixed = chain::jsdoc_map("Object.<string, string|number>").unwrap_err();
    assert_eq!(mixed.code(), Code::MapValueMixed);
}

#[test]
fn folded_constant_undefined_is_reported() {
    let segs = [Segment::const_index(-1.0, SegType::Present, true)];
    let p = chain::plan(&Chain::item(&segs));
    assert!(p.is_constant_undefined());
    assert!(p.steps().is_empty());
    assert!(p.diagnostics().is_empty());
}

#[test]
fn nullable_map_union_keeps_nullability() {
    // `| null` 是语料里最常见的联合写法（宽松比较 111 处）。
    // 剥 `>` 之前先拆联合，否则结尾的 `null` 会让 `strip_suffix('>')` 静默失败，
    // 元素类型变成 `string>|null` 并把可空性丢掉。
    for src in [
        "Object.<string, string>|null",
        "{Object.<string, number>|null}",
        "Object.<string, string> | undefined",
        "null|Object.<string, string>",
        "{[k: string]: number} | null",
        "(Object.<string, string>|null)",
        "{(Object.<string, boolean>|null)}",
    ] {
        let m = chain::jsdoc_map(src).expect("合法").expect("是字典");
        assert!(m.is_nullable(), "{src}");
        assert!(
            !m.value().contains('|'),
            "{src} 的值类型不该带联合残渣：{}",
            m.value()
        );
        assert!(matches!(m.seg_type(), SegType::OptMap(_)), "{src}");
    }

    // 非可空写法不受影响
    let plain = chain::jsdoc_map("Object.<string, string>")
        .expect("合法")
        .expect("是字典");
    assert!(!plain.is_nullable());
    assert_eq!(plain.seg_type(), SegType::Map("string"));

    // 联合了别的容器类型就不是单一字典
    assert!(
        chain::jsdoc_map("Object.<string, string>|Array<string>")
            .expect("可解析")
            .is_none()
    );
    // 元素类型只有 null/undefined 时没有可生成的值类型，不算字典
    assert!(
        chain::jsdoc_map("Object.<string, null>")
            .expect("可解析")
            .is_none()
    );
    assert!(
        chain::jsdoc_map("Object.<string, (undefined)>")
            .expect("可解析")
            .is_none()
    );
    // 结尾多一个 `>` 是残缺类型，不能猜个值类型糊过去
    assert!(
        chain::jsdoc_map("Object.<string, string>>")
            .expect("可解析")
            .is_none()
    );
    // 值类型自身联合仍然是 E_MAP_VALUE_MIXED，括号不能把它藏起来
    assert!(chain::jsdoc_map("Object.<string, string|number>").is_err());
    assert!(chain::jsdoc_map("Object.<string, (string|number)>").is_err());
    // 括号包起来的单一类型照常识别
    let wrapped = chain::jsdoc_map("Object.<string, (string)>")
        .expect("合法")
        .expect("是字典");
    assert_eq!(wrapped.value(), "string");
}

#[test]
fn nullable_map_container_requires_optional_chain() {
    let bare = [
        seg("tags", SegType::OptMap("string"), false),
        seg("x", SegType::Present, false),
    ];
    let p = chain::plan(&Chain::item(&bare));
    assert_eq!(p.steps(), &[Step::OptField("tags"), Step::MapField("x")]);
    assert!(p.returns_option());
    assert_eq!(p.diagnostics()[0].code(), Code::NonOptOnOptional);

    // `item.tags?.x`：`?.` 记在 `x` 上，不再报错
    let ok = [
        seg("tags", SegType::OptMap("string"), false),
        seg("x", SegType::Present, true),
    ];
    let p = chain::plan(&Chain::item(&ok));
    assert!(p.diagnostics().is_empty());
    assert!(p.returns_option());

    // 可空字典上的变量键同样合法，且退化为 Option
    let vk = [
        seg("tags", SegType::OptMap("string"), false),
        Segment::var_index("k", IndexTy::I64, SegType::Present, true),
    ];
    let p = chain::plan(&Chain::item(&vk));
    assert!(p.diagnostics().is_empty());
    assert_eq!(p.steps()[1], Step::VarIndex(IndexTy::I64));

    // 可空字典上的非规范数字键仍走字符串形式检查
    let neg = [
        seg("tags", SegType::OptMap("string"), false),
        Segment::const_index(-1.0, SegType::Present, true),
    ];
    let p = chain::plan(&Chain::item(&neg));
    assert_eq!(p.diagnostics()[0].code(), Code::MapNonCanonicalIndex);
}

#[test]
fn nullable_and_plain_map_get_distinct_names() {
    // 同一路径在 `Object.<string,T>` 与 `Object.<string,T>|null` 下的生成签名不同，
    // 去重键必须带上可空性，否则两条链同名但签名不一致
    let plain = [seg("tags", SegType::Map("string"), false)];
    let nullable = [seg("tags", SegType::OptMap("string"), false)];
    let names =
        chain::assign_names(&[Chain::item(&plain), Chain::item(&nullable)]).expect("命名不冲突");
    assert_ne!(names[0].fn_name(), names[1].fn_name());
}

#[test]
fn js_path_escapes_field_names_that_could_inject_doc_comments() {
    let segs = [
        seg("a\nfn injected() {}", SegType::Present, false),
        Segment::var_index(
            "k\rprintln!(\"pwned\")",
            IndexTy::I64,
            SegType::Present,
            false,
        ),
    ];
    let names = chain::assign_names(&[Chain::item(&segs)]).unwrap();
    let path = names[0].js_path();
    assert!(!path.contains('\n'), "{path:?}");
    assert!(!path.contains('\r'), "{path:?}");
    assert!(path.contains("\\nfn injected() {}"), "{path:?}");
    assert!(path.contains("\\rprintln!"), "{path:?}");
}
