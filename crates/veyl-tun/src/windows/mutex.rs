//! 跨进程串行化 Wintun 适配器的创建。
//!
//! 2026-12-05 真机：veyl 与 veyl-cli 的两个内核几乎同时启动（14:10:47 / 14:10:50）。
//! 两个 Wintun 设备创建并发进行时，后者的创建在驱动 / PnP 设备安装里卡死 90 秒：
//! 没有日志、适配器没有出现、控制口不可达，期间**整机网络不可用**；进程死亡后
//! 恢复。另一个产品已经稳定运行时再创建则一切正常（同日 12:43 验证）。结论：
//! Windows 的 Wintun 驱动 / PnP 安装承受不了两个产品并发创建。
//!
//! 两个产品的特权服务都以 LocalSystem 跑在 Session 0，可以共享 `Global\` 命名
//! 对象。这里用同名互斥锁把「清理旧设备 → 启动 sing-box → 等内核就绪」整段
//! 串行化：锁只在**启动窗口**持有，隧道跑起来之后不再占锁。稳态下同一时刻只
//! 允许一条隧道——后连者会强制接管另一产品的隧道（停其内核、删其适配器，见
//! `windows\conflict.rs`），而不是两条隧道并存。
//!
//! 锁是**尽力而为**的：拿不到（没有 `SeCreateGlobalPrivilege` 的普通用户进程）
//! 或等待超时，都记一条日志后照常继续。串行化是为了防系统级卡死，不能反过来
//! 让连接失败。
//!
//! 注意：串行化只在**真的持有锁**时成立。取得锁（`owns()`）时另一个产品的启动
//! 窗口不可能与本次并发；等锁超时 / 建锁失败时按上面的降级路径继续，此时两个
//! 产品的启动可能并发，串行化不保证。

use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

use super::log::ServiceLog;

/// 两个产品共用的锁名。服务进程在 Session 0，必须用 `Global\` 命名空间：
/// 默认的 `Local\` 只在本会话可见，另一个产品的服务看不见这把锁。
pub const ADAPTER_LIFECYCLE_MUTEX: &str = r"Global\VeylTunAdapterLifecycle";

/// 等锁上限。持锁方的启动段本身有界（冲突接管 ≤7 秒：停对方内核 ≤5 秒 + 等
/// 适配器释放 ≤2 秒；check ≤30 秒、清理设备 ≤10 秒、内核就绪 ≤30 秒、就绪
/// 失败后清适配器 ≤10 秒，合计 ≤87 秒），90 秒只在对方卡死或崩溃时才用得到；
/// 到点放弃等待、照常继续，避免把连接卡死在一个死锁里。
pub const ADAPTER_LIFECYCLE_WAIT: Duration = Duration::from_secs(90);

/// 互斥锁的 RAII 守卫：离开作用域时释放（只在确实持有时）并关闭句柄。
///
/// 启动流程里的所有错误路径都靠 Drop 释放，不需要在每个 `return` 前手写清理。
pub struct AdapterLifecycleLock {
    handle: HANDLE,
    owned: bool,
}

impl AdapterLifecycleLock {
    /// 是否真的拿到了锁。等待超时 / 创建失败时为 false——调用方照常继续。
    pub fn owns(&self) -> bool {
        self.owned
    }
}

impl Drop for AdapterLifecycleLock {
    fn drop(&mut self) {
        if self.handle.is_null() {
            return;
        }
        if self.owned {
            unsafe { ReleaseMutex(self.handle) };
        }
        unsafe { CloseHandle(self.handle) };
    }
}

/// 获取跨进程的 Wintun 适配器生命周期锁（尽力而为，永不失败）。
pub fn lock_adapter_lifecycle(log: &ServiceLog) -> AdapterLifecycleLock {
    acquire(ADAPTER_LIFECYCLE_MUTEX, ADAPTER_LIFECYCLE_WAIT, log)
}

/// 按名字获取互斥锁。名字参数化只为测试能用 `Local\` 名字：普通测试进程没有
/// `SeCreateGlobalPrivilege`，建不出 `Global\` 对象。
fn acquire(name: &str, timeout: Duration, log: &ServiceLog) -> AdapterLifecycleLock {
    let wide = super::wide(name);
    // bInitialOwner = 0：创建者不自动持有，统一走 WaitForSingleObject，
    // 这样「对象由谁创建」不影响加锁语义。
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, wide.as_ptr()) };
    if handle.is_null() {
        log.warn(format!(
            "无法创建跨进程适配器锁 {name}（Win32 {}），本次跳过串行化",
            unsafe { GetLastError() }
        ));
        return AdapterLifecycleLock {
            handle: std::ptr::null_mut(),
            owned: false,
        };
    }

    let started = Instant::now();
    let millis = timeout.as_millis().min(u32::MAX as u128) as u32;
    match unsafe { WaitForSingleObject(handle, millis) } {
        WAIT_OBJECT_0 => {
            let waited = started.elapsed();
            // 只在真的排了队时记一条：正常启动这把锁瞬间可得，
            // 不需要每个连接都多一行日志。
            if waited >= Duration::from_millis(100) {
                log.info(format!(
                    "等待另一个产品的适配器生命周期锁 {}ms 后取得",
                    waited.as_millis()
                ));
            }
            AdapterLifecycleLock { handle, owned: true }
        }
        WAIT_ABANDONED => {
            // 上一个持有者（另一个产品的服务）在持锁期间退出 / 崩溃：系统已经
            // 把锁的所有权交给我们，照常认为拿到。
            log.warn("适配器锁的上一个持有者异常退出，已接管");
            AdapterLifecycleLock { handle, owned: true }
        }
        WAIT_TIMEOUT => {
            log.warn(format!(
                "等待适配器锁超过 {} 秒，跳过串行化直接启动",
                timeout.as_secs()
            ));
            AdapterLifecycleLock { handle, owned: false }
        }
        other => {
            log.warn(format!("等待适配器锁失败（wait={other}），跳过串行化"));
            AdapterLifecycleLock { handle, owned: false }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_name(tag: &str) -> String {
        // Local\：测试进程通常是普通用户，建不出 Global\ 对象。
        format!("Local\\veyl-mutex-{tag}-{:016x}", rand::random::<u64>())
    }

    /// 锁名固定且带 `Global\` 前缀：两个产品的服务都在 Session 0，
    /// `Local\` 命名空间互相看不见。
    #[test]
    fn the_lock_name_is_global_and_stable() {
        assert_eq!(ADAPTER_LIFECYCLE_MUTEX, r"Global\VeylTunAdapterLifecycle");
        assert!(ADAPTER_LIFECYCLE_MUTEX.starts_with("Global\\"));
    }

    /// 等锁超时不算失败：guard 报告未持有；Drop 也**不能**把持有者的锁释放掉。
    #[test]
    fn a_timed_out_waiter_continues_without_owning_the_mutex() {
        let name = test_name("timeout");
        let holder = acquire(&name, Duration::from_secs(1), &ServiceLog::disabled());
        assert!(holder.owns());

        // 另一个线程等 50ms 就放弃：超时路径必须返回未持有的 guard。
        let waiter_name = name.clone();
        let waiter = std::thread::spawn(move || {
            let guard = acquire(
                &waiter_name,
                Duration::from_millis(50),
                &ServiceLog::disabled(),
            );
            assert!(!guard.owns(), "等待超时不能假装拿到了锁");
            // guard 在这里 Drop：未持有就不得 ReleaseMutex。
        });
        waiter.join().unwrap();

        // 持有者仍是持有者：再来一个短等待同样拿不到。
        let third_name = name.clone();
        let third = std::thread::spawn(move || {
            acquire(&third_name, Duration::from_millis(50), &ServiceLog::disabled()).owns()
        });
        assert!(!third.join().unwrap(), "超时方 Drop 不能释放持有者的锁");

        drop(holder);

        // 持有者 Drop 之后锁必须真的被释放。
        let after = std::thread::spawn(move || {
            acquire(&name, Duration::from_secs(1), &ServiceLog::disabled()).owns()
        });
        assert!(after.join().unwrap(), "持有者 Drop 之后锁必须可用");
    }

    /// 真正的互斥：一个线程持锁期间，另一个线程必须等；放行后才能取得。
    #[test]
    fn a_second_waiter_blocks_until_the_holder_releases() {
        let name = test_name("serial");
        let (holding_tx, holding_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let holder = {
            let name = name.clone();
            std::thread::spawn(move || {
                let guard = acquire(&name, Duration::from_secs(1), &ServiceLog::disabled());
                assert!(guard.owns());
                holding_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                // guard 在这里 Drop。
            })
        };
        holding_rx.recv().unwrap();

        // 持锁期间：短等待拿不到。
        let blocked = acquire(&name, Duration::from_millis(100), &ServiceLog::disabled());
        assert!(!blocked.owns());
        drop(blocked);

        release_tx.send(()).unwrap();
        holder.join().unwrap();

        // 持有者退出作用域后：立刻可得。
        let acquired = acquire(&name, Duration::from_secs(1), &ServiceLog::disabled());
        assert!(acquired.owns());
    }

    /// 持有者线程退出且没有释放（进程崩溃 / 线程被杀）：下一个等待者拿到
    /// `WAIT_ABANDONED`，必须按已持有处理，不能因此跳过串行化。
    #[test]
    fn an_abandoned_mutex_is_taken_over() {
        let name = test_name("abandoned");
        let abandoned_name = name.clone();
        std::thread::spawn(move || {
            let guard = acquire(
                &abandoned_name,
                Duration::from_secs(1),
                &ServiceLog::disabled(),
            );
            assert!(guard.owns());
            // 线程退出前不释放、也不关闭：模拟持锁进程崩溃。
            std::mem::forget(guard);
        })
        .join()
        .unwrap();

        let guard = acquire(&name, Duration::from_secs(1), &ServiceLog::disabled());
        assert!(guard.owns(), "abandoned 的锁必须被接管");
    }
}
