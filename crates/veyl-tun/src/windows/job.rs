//! Windows Job Object：应用自持的常驻内核与应用进程同生共死。
//!
//! Windows 默认不清理子进程：父进程无论正常退出、崩溃还是被任务管理器强杀，
//! 子进程都会继续跑。`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` 把这条规则交给内核：
//! job 的最后一个句柄关闭时，系统终止 job 内的所有进程。应用进程活着就一直
//! 持有句柄（见 [`assign_to_global`]），所以应用进程一死，句柄必然关闭，内核
//! 随之消失，没有孤儿窗口。
//!
//! 这是 OS 级兜底，不替代应用自己的元数据清扫与看门狗——那两层保留，纵深防御。
//! 只挂**应用进程自己 spawn 的常驻内核**：TUN 的 sing-box 由服务（Session 0）
//! 持有，挂进应用的 job 会在应用退出时误杀隧道，语义正好相反，绝不能挂。

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE};

/// 带 `KILL_ON_JOB_CLOSE` 的作业对象。句柄持有到它被 drop 为止。
pub struct KillOnCloseJob {
    handle: OwnedHandle,
}

impl KillOnCloseJob {
    pub fn create() -> io::Result<Self> {
        let raw: HANDLE = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        // OwnedHandle 在 drop 时关句柄；最后一个句柄一关，成员进程即被系统杀掉。
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };

        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = unsafe {
            SetInformationJobObject(
                handle.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const core::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { handle })
    }

    /// 把 `pid` 对应的进程挂进 job。
    ///
    /// 调用方必须仍然持有该子进程的 `Child`：Windows 上 `Child` 持有进程句柄，
    /// 只要句柄还在，这个 pid 就不会被系统复用，按 pid 打开的必然还是刚 spawn
    /// 的那个进程。
    ///
    /// 注意：进程已经退出、但调用方仍持有它的句柄时，`OpenProcess` 仍会成功，
    /// 而 `AssignProcessToJobObject` 实测返回 `ERROR_ACCESS_DENIED`（Win10，
    /// 2026-12 实测）。接入点必须先用 `try_wait()` 区分「已退出」与「挂不进去」：
    /// 进程已退出就没有孤儿，不应当成失败。
    pub fn assign_pid(&self, pid: u32) -> io::Result<()> {
        let process: HANDLE =
            unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid) };
        if process.is_null() {
            return Err(io::Error::last_os_error());
        }
        let ok = unsafe { AssignProcessToJobObject(self.handle.as_raw_handle(), process) };
        let result = if ok == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        };
        unsafe { CloseHandle(process) };
        result
    }
}

/// 把 `pid` 挂进全应用共用的 job。第一次调用时创建，句柄持有到应用进程退出。
///
/// 并发首次调用只会产生一个赢家：输的那份 job 还没有任何成员（assign 发生在
/// 拿到全局 job 之后），在这里 drop 关掉无害。
pub fn assign_to_global(pid: u32) -> io::Result<()> {
    static JOB: OnceLock<KillOnCloseJob> = OnceLock::new();
    let job = match JOB.get() {
        Some(job) => job,
        None => {
            let created = KillOnCloseJob::create()?;
            let _ = JOB.set(created);
            JOB.get().expect("job 刚刚设置")
        }
    };
    job.assign_pid(pid)
}

#[cfg(test)]
mod tests {
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    use windows_sys::Win32::System::JobObjects::QueryInformationJobObject;

    use super::*;

    fn spawn_long_lived() -> Child {
        Command::new("cmd")
            .args(["/C", "ping -n 60 127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("启动测试子进程失败")
    }

    fn wait_for_exit(child: &mut Child, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            if child.try_wait().expect("查询子进程状态失败").is_some() {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn a_created_job_carries_kill_on_job_close() {
        let job = KillOnCloseJob::create().unwrap();
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        let mut returned = 0u32;
        let ok = unsafe {
            QueryInformationJobObject(
                job.handle.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                &mut info as *mut _ as *mut core::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                &mut returned,
            )
        };
        assert_ne!(ok, 0, "查询 job 失败：{}", io::Error::last_os_error());
        assert_ne!(
            info.BasicLimitInformation.LimitFlags & JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            0,
            "job 必须带 KILL_ON_JOB_CLOSE"
        );
    }

    #[test]
    fn invalid_pid_fails() {
        let job = KillOnCloseJob::create().unwrap();
        assert!(job.assign_pid(0).is_err(), "pid 0 不存在，必须报错");
    }

    /// spawn→assign 竞态的另一端（2026-12 本机实测）：进程已经退出、但调用方
    /// 仍持有 `Child`（进程句柄未关，pid 不会被复用）时，`OpenProcess` 成功、
    /// `AssignProcessToJobObject` 返回 `ERROR_ACCESS_DENIED`。接入点必须用
    /// `try_wait()` 把它识别为「已退出」（无孤儿），而不是「挂 job 失败」。
    #[test]
    fn assigning_an_exited_process_fails() {
        let job = KillOnCloseJob::create().unwrap();
        let mut child = Command::new("cmd")
            .args(["/C", "exit 0"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        assert!(
            wait_for_exit(&mut child, Duration::from_secs(10)),
            "子进程必须能退出"
        );
        let result = job.assign_pid(child.id());
        assert!(
            result.is_err(),
            "已退出的进程不该被挂进 job（实测 ERROR_ACCESS_DENIED）：{result:?}"
        );
    }

    #[test]
    fn the_global_job_accepts_a_child() {
        let mut child = spawn_long_lived();
        assign_to_global(child.id()).expect("全局 job 必须能接收子进程");
        let _ = child.kill();
        let _ = child.wait();
    }

    /// 关掉 job 的最后一个句柄，成员必须被系统杀掉——这正是应用崩溃或被任务
    /// 管理器强杀时发生的事（它持有的句柄由内核关闭）。
    #[test]
    fn closing_the_last_handle_kills_members() {
        let job = KillOnCloseJob::create().unwrap();
        let mut child = spawn_long_lived();
        job.assign_pid(child.id()).unwrap();
        assert!(
            child.try_wait().unwrap().is_none(),
            "子进程挂进 job 后应该还在跑"
        );

        drop(job);

        let exited = wait_for_exit(&mut child, Duration::from_secs(5));
        if !exited {
            let _ = child.kill();
            let _ = child.wait();
        }
        assert!(exited, "job 句柄关闭后成员进程必须被杀掉");
    }
}
