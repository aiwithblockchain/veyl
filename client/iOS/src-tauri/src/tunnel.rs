//! 已移到 `crates/veyl-client-core`；本文件只做转发，保持 `crate::tunnel::…` 路径不变。
//!
//! 状态机与宿主抽象两端共用；iOS 的 Swift 宿主与 Android 的 Kotlin 宿主各自实现
//! `TunnelHost` / `SecretStore`。

pub use veyl_client_core::tunnel::*;
