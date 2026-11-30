#![forbid(unsafe_code)]
#![deny(missing_docs)]

//! 把无副作用的小段 JavaScript 谓词编译成 Rust 原生求值器。
//!
//! 设计约束（对外承诺）：
//!
//! - **运行时零依赖**：不引入 JS 引擎、不引入 serde、不引入 async-graphql；
//! - **无 feature**：只有一种编译形态；
//! - **无 `unsafe`**：`#![forbid(unsafe_code)]`；
//! - **不做副作用**：函数声明、循环、正则、`Date`、`Math`、赋值一律编译期拒绝。
//!
//! 支持与不支持的语法清单、以及逐条语义，见仓库 README。
//!
//! 实现进度：本阶段（M0–M1）提供值模型、错误类型与语义层；
//! `compile` 与 `Program` 在 M2–M3 落地。

mod error;
mod semantics;
mod value;

pub use error::{Error, ErrorKind};
pub use value::{Data, Kind};
