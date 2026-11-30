# Changelog

格式参考 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)，版本号遵循语义化版本。

## [Unreleased]

### Added

- 仓库骨架：`Cargo.toml`（edition 2024、MSRV 1.85、运行时零依赖、无 feature）、
  CI（fmt / clippy `-D warnings` / test / doc）、MIT LICENSE、`.gitignore`、
  `audit/`（`publish = false`，语料目录不入库）。
- 值模型：`Kind`（Null/Bool/Number/String/Array/Object）、
  `Data<'a>` 只读 Copy 游标（`kind`/`get`/`at`/`len`/`as_str`/`as_f64`/`as_bool`）。
- 错误模型：`Error`、`ErrorKind`（Syntax/Unsupported/Type/Runtime/Limit），带源码偏移。
- 语义层：`truthy`、`strict_eq`、`loose_eq`、`compare`、`to_number`、
  `utf16_len`、`parse_int`，逐条单测覆盖（真值 / 严格相等 / 抽象相等 / 定序 / 长度 / 解析）。
- README：定位、与 `js2rust` 的区别、统一适配器写法、语法契约、语义表、上限、路线图。

### Notes

- `compile` 与 `Program` 尚未提供（M2–M3 落地）；当前版本不可用于生产。
