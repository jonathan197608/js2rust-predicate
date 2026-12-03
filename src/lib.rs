#![forbid(unsafe_code)]
#![deny(missing_docs)]

//! 把无副作用的小段 JavaScript 谓词编译成 Rust 原生求值器。
//!
//! 设计约束（对外承诺）：
//!
//! - **运行时零依赖**：不引入 JS 引擎、不引入 serde、不引入 async-graphql；
//! - **无 feature**：只有一种编译形态；
//! - **无 `unsafe`**：`#![forbid(unsafe_code)]`；
//! - **不做副作用**：函数声明、循环、正则、赋值表达式、`Date` 之外的其它内置对象一律编译期
//!   拒绝；允许对局部变量做语句级赋值，但改不了 `item`/`params`。
//!   `Date` 只保留时刻语义（内部是一个时刻值，不是毫秒数字：对象真值恒真，
//!   `==`/`===` 按对象规则处理，见 README「日期与算术」），`Math` 只开放 `floor`。
//!
//! 支持与不支持的语法清单、以及逐条语义，见仓库 README。
//!
//! 除了运行期求值，本 crate 也提供编译期检查 API（[`chain`]、[`nulls`]），
//! 供 codegen 侧（如 js2rust 的定型 struct 模式）判断一条链该怎么生成、
//! JS 的空值写法是否与定型类型冲突。
//!
//! 用法：`compile(src)?` 得到 [`Program`]，再对每行调用 [`Program::eval`]。
//! 缓存、JSON 解析、异步集成都留给调用方。

mod ast;
/// 本 crate 的版本号，供清单头与下游日志使用。
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub mod chain;
mod compile;
mod date;
mod error;
mod eval;
mod lexer;
pub mod nulls;
mod parser;
mod semantics;
mod set;
mod value;

pub use compile::{Program, compile};
pub use error::{Error, ErrorKind};
pub use value::{Data, Kind};
