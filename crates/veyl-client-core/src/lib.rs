//! Veyl 移动端客户端核心：iOS 与 Android 共用的订阅解析、拉取与模型。
//!
//! 本 crate 只放平台无关的业务模块；隧道、密钥与系统集成由各端的
//! 移动插件实现（iOS Swift / Android Kotlin），这里不出现平台分支。

pub mod fetch;
pub mod models;
pub mod subscription_url;
