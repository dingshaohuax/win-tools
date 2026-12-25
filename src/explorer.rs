//! Restart only the current desktop shell, using Windows Restart Manager.
//! Never terminate a process or request a forced shutdown.
use crate::arrows;
use std::{io, ptr::null, thread, time::Duration};
use windows_sys::Win32::{
    Foundation::*,
    System::{RestartManager::*, Threading::*},
    UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId},
};

fn ticks(time: FILETIME) -> u64 {
    (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
}

fn shell() -> Option<RM_UNIQUE_PROCESS> {
    // GetShellWindow is scoped to our desktop, not every explorer.exe instance.
    unsafe {
        let window = GetShellWindow();
        let mut pid = 0;
        if window.is_null() || GetWindowThreadProcessId(window, &mut pid) == 0 {
            return None;
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let mut times = [FILETIME::default(); 4];
        let ok = GetProcessTimes(
            process,
            &mut times[0],
            &mut times[1],
            &mut times[2],
            &mut times[3],
        );
        CloseHandle(process);
        (ok != 0).then_some(RM_UNIQUE_PROCESS {
            dwProcessId: pid,
            ProcessStartTime: times[0],
        })
    }
}

/// A hint about cached icons, never a claim about the pixels on the desktop.
pub fn predates_arrow_change() -> bool {
    arrows::last_change()
        .zip(shell())
        .is_some_and(|(change, shell)| ticks(shell.ProcessStartTime) < change)
}

fn check(code: u32) -> Result<(), String> {
    if code == ERROR_SUCCESS {
        return Ok(());
    }
    Err(format!(
        "Windows 无法安全重启资源管理器。请稍后重试，或注销并重新登录。\n{}",
        io::Error::from_raw_os_error(code as i32)
    ))
}

struct Session(u32);
impl Drop for Session {
    fn drop(&mut self) {
        unsafe {
            RmEndSession(self.0);
        }
    }
}

fn eligible(expected: RM_UNIQUE_PROCESS, info: &RM_PROCESS_INFO, reason: u32) -> bool {
    reason == RmRebootReasonNone as u32
        && info.ApplicationType == RmExplorer
        && info.bRestartable != 0
        && info.Process.dwProcessId == expected.dwProcessId
        && ticks(info.Process.ProcessStartTime) == ticks(expected.ProcessStartTime)
}

impl Session {
    fn prepare(target: RM_UNIQUE_PROCESS) -> Result<Self, String> {
        let mut handle = 0;
        let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
        // A single-entry result buffer deliberately rejects any other affected
        // processes (ERROR_MORE_DATA), even if Windows considers them restartable.
        unsafe {
            check(RmStartSession(&mut handle, 0, key.as_mut_ptr()))?;
            let session = Self(handle);
            check(RmRegisterResources(
                handle,
                0,
                null(),
                1,
                &target,
                0,
                null(),
            ))?;
            let (mut needed, mut count, mut reason) = (0, 1, 0);
            let mut info = RM_PROCESS_INFO::default();
            check(RmGetList(
                handle,
                &mut needed,
                &mut count,
                &mut info,
                &mut reason,
            ))?;
            #[cfg(test)]
            eprintln!(
                "Restart Manager count {count} type {} restartable {} reason {reason}",
                info.ApplicationType, info.bRestartable
            );
            if count != 1 || !eligible(target, &info, reason) {
                return Err(
                    "未确认当前资源管理器可单独重启，已取消操作。请注销后重新登录。".into(),
                );
            }
            Ok(session)
        }
    }
}

/// Run automatically on the GUI's worker thread after a verified arrow change.
/// A failed restart leaves the saved settings in place for the next sign-in.
pub fn restart() -> Result<(), String> {
    let old = shell().ok_or("找不到当前桌面的资源管理器，请注销后重新登录。")?;
    let session = Session::prepare(old)?;
    // Let Windows veto shutdown (for example while copying files). Pair the
    // request with RmRestart even on partial failure, as required by the API.
    let (stop, start) = unsafe {
        let stop = RmShutdown(session.0, RmShutdownOnlyRegistered as u32, None);
        (stop, RmRestart(session.0, 0, None))
    };
    for _ in 0..60 {
        if let Some(current) = shell() {
            if ticks(current.ProcessStartTime) > ticks(old.ProcessStartTime) {
                return Ok(());
            }
            check(stop)?;
        }
        thread::sleep(Duration::from_millis(200));
    }
    if shell().is_none() {
        return Err("尚未检测到桌面。如果任务栏没有恢复，请按 Ctrl+Shift+Esc 打开任务管理器，选择“运行新任务”，输入 explorer.exe 并确定。".into());
    }
    check(start)?;
    Err(
        "未检测到资源管理器重新启动。可在任务管理器中重启 Windows 资源管理器，或注销后重新登录。"
            .into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restart_requires_a_verified_single_restartable_explorer() {
        let target = RM_UNIQUE_PROCESS {
            dwProcessId: 13,
            ..Default::default()
        };
        let mut info = RM_PROCESS_INFO {
            Process: target,
            ApplicationType: RmExplorer,
            bRestartable: 1,
            ..Default::default()
        };
        assert!(eligible(target, &info, 0));
        assert!(!eligible(target, &info, 1));
        info.bRestartable = 0;
        assert!(!eligible(target, &info, 0));
        info.bRestartable = 1;
        info.ApplicationType = RmMainWindow;
        assert!(!eligible(target, &info, 0));
        info.ApplicationType = RmExplorer;
        info.Process.ProcessStartTime.dwLowDateTime = 1;
        assert!(!eligible(target, &info, 0));
        info.Process = target;
        info.Process.dwProcessId += 1;
        assert!(!eligible(target, &info, 0));
    }

    #[test]
    #[ignore = "requires an interactive Windows desktop, does not restart anything"]
    fn inspect_only() {
        let target = shell().unwrap();
        eprintln!(
            "current desktop shell predates saved settings: {}",
            predates_arrow_change()
        );
        let _session = Session::prepare(target).unwrap();
    }
}
