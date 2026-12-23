//! 订阅链接的密钥存储抽象。
//!
//! 正式实现由各端插件提供：iOS 由 Swift 插件写 Keychain（service = `org.dessage.veyl.ios`，
//! account = profile id，§7），Android 由 Kotlin 插件写 Keystore / 加密存储。
//! 在插件接好之前使用 [`UnsupportedSecretStore`]：所有操作返回
//! [`SecretError::Unsupported`]，**绝不落明文**。
//!
//! 按 PC 评审 B5，真实实现必须允许「缺失/损坏时覆盖重建」，不能因为旧条目
//! 解不开就永久拒绝写入。

use std::future::Future;
use std::pin::Pin;

pub type SecretFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub trait SecretStore: Send + Sync {
    fn set<'a>(
        &'a self,
        account: &'a str,
        value: &'a str,
    ) -> SecretFuture<'a, Result<(), SecretError>>;
    fn get<'a>(&'a self, account: &'a str)
    -> SecretFuture<'a, Result<Option<String>, SecretError>>;
    fn delete<'a>(&'a self, account: &'a str) -> SecretFuture<'a, Result<(), SecretError>>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SecretError {
    /// 当前构建还没有接入 Keychain 插件。
    #[error("当前构建还没有接入系统钥匙串")]
    Unsupported,
    /// Keychain 调用失败（损坏、权限、系统拒绝等）。
    #[error("钥匙串操作失败")]
    Failed,
}

/// 未接插件前的占位实现：不保存任何内容。
pub struct UnsupportedSecretStore;

impl SecretStore for UnsupportedSecretStore {
    fn set<'a>(
        &'a self,
        _account: &'a str,
        _value: &'a str,
    ) -> SecretFuture<'a, Result<(), SecretError>> {
        Box::pin(async { Err(SecretError::Unsupported) })
    }

    fn get<'a>(
        &'a self,
        _account: &'a str,
    ) -> SecretFuture<'a, Result<Option<String>, SecretError>> {
        Box::pin(async { Err(SecretError::Unsupported) })
    }

    fn delete<'a>(&'a self, _account: &'a str) -> SecretFuture<'a, Result<(), SecretError>> {
        Box::pin(async { Err(SecretError::Unsupported) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_placeholder_never_stores_plaintext() {
        let store = UnsupportedSecretStore;
        assert_eq!(
            store
                .set("p1", "https://veyl:mp_x@example.com/v1/mobile/profile")
                .await,
            Err(SecretError::Unsupported)
        );
        assert_eq!(store.get("p1").await, Err(SecretError::Unsupported));
        assert_eq!(store.delete("p1").await, Err(SecretError::Unsupported));
    }
}
