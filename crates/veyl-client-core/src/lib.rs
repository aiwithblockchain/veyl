//! Veyl 移动端客户端核心：iOS 与 Android 共用的订阅解析、拉取与模型。
//!
//! 本 crate 只放平台无关的业务模块：隧道与密钥的系统实现由各端插件提供
//! （iOS Swift / Android Kotlin），状态机与抽象在本 crate。这里不出现
//! `cfg(target_os)`；Unix 权限位用 `cfg(unix)`（Android / iOS 都是 Unix）。

pub mod assemble;
pub mod bridge;
mod doh;
pub mod fetch;
pub mod models;
pub mod secrets;
pub mod service;
pub mod store;
pub mod subscription_url;
pub mod tunnel;
