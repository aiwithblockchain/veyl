//! 多个进程共用的路径常量。
//!
//! 被 App、特权 helper 与代理看门狗同时用 `#[path]` 引入（都在 crate 根），
//! 避免同一字符串在几个二进制里各写一份。

/// 家目录下的数据目录名。
pub const DATA_DIR_NAME: &str = ".veyl-cli";
