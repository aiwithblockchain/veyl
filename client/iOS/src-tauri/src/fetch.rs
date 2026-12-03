//! 已移到 `crates/veyl-client-core`；本文件只做转发，保持 `crate::fetch::…` 路径不变。
//!
//! UA 格式保持 `veyl-ios/<版本>` 不变，版本号随 core crate 变（1.0.2 → 0.1.0）；
//! P0-4 由 App 注入实际版本，届时消除这个差异。

pub use veyl_client_core::fetch::*;
