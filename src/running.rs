//! Close only instances matched to this user's scanned logon applications.
//! Keep a process handle through both confirmation dialogs. Neither a name
//! match nor a recycled process ID is sufficient authority to end a process.
use crate::startup::Entry;
use std::{
    collections::{HashMap, HashSet},
    io,
    ptr::null_mut,
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::*,
    Security::*,
    System::{Diagnostics::ToolHelp::*, Threading::*},
    UI::WindowsAndMessaging::*,
};

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

#[derive(PartialEq, Eq)]
struct Owner {
    session: u32,
    sid: Vec<u8>,
}

fn owner(process: HANDLE) -> Option<Owner> {
    unsafe {
        let mut token = null_mut();
        if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let token = Handle(token);
        let mut session = 0u32;
        let mut size = 0;
        // Pointer-aligned storage for TOKEN_USER and its inline SID.
        let mut user = [0usize; 64];
        if GetTokenInformation(
            token.0,
            TokenSessionId,
            (&raw mut session).cast(),
            4,
            &mut size,
        ) == 0
            || GetTokenInformation(
                token.0,
                TokenUser,
                user.as_mut_ptr().cast(),
                size_of_val(&user) as u32,
                &mut size,
            ) == 0
        {
            return None;
        }
        let sid = (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        let sid = std::slice::from_raw_parts(sid.cast::<u8>(), GetLengthSid(sid) as usize).to_vec();
        Some(Owner { session, sid })
    }
}

fn ordinary(process: HANDLE) -> bool {
    let mut critical = 1;
    unsafe { IsProcessCritical(process, &mut critical) != 0 && critical == 0 }
}

fn normalized(path: &str) -> String {
    path.strip_prefix(r"\\?\").unwrap_or(path).to_lowercase()
}

struct Instance {
    pid: u32,
    process: Handle,
    name: String,
}

impl Instance {
    fn running(&self) -> bool {
        unsafe { WaitForSingleObject(self.process.0, 0) == WAIT_TIMEOUT }
    }

    fn identify(pid: u32, user: &Owner, targets: &HashMap<String, String>) -> Option<Self> {
        unsafe {
            let raw = OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                0,
                pid,
            );
            if raw.is_null() {
                return None;
            }
            let process = Handle(raw);
            let mut image = vec![0u16; 32768];
            let mut len = image.len() as u32;
            if QueryFullProcessImageNameW(raw, 0, image.as_mut_ptr(), &mut len) == 0 {
                return None;
            }
            let path = String::from_utf16(&image[..len as usize]).ok()?;
            let name = targets.get(&normalized(&path))?.clone();
            if !ordinary(raw) || owner(raw)? != *user {
                return None;
            }
            Some(Self { pid, process, name })
        }
    }

    fn force(&self) {
        unsafe {
            if !self.running() || !ordinary(self.process.0) {
                return;
            }
            // No elevation. Reopen with termination rights only after the
            // separate force-exit confirmation, and compare kernel objects.
            let raw = OpenProcess(PROCESS_TERMINATE, 0, self.pid);
            if !raw.is_null() {
                let target = Handle(raw);
                if CompareObjectHandles(self.process.0, target.0) != 0 {
                    TerminateProcess(target.0, 1);
                }
            }
        }
    }
}

pub struct Plan {
    instances: Vec<Instance>,
}

impl Plan {
    pub fn discover(items: &[Entry]) -> Result<Self, String> {
        let user = owner(unsafe { GetCurrentProcess() }).ok_or("无法核实当前登录账户。")?;
        let mut targets = HashMap::new();
        let mut files = HashSet::new();
        let me = std::env::current_exe()
            .and_then(|p| p.canonicalize())
            .map_err(|e| e.to_string())?;
        for item in items.iter().filter(|e| e.enabled.is_some()) {
            let Ok(path) = item.path.canonicalize() else {
                continue;
            };
            if path == me
                || !path
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("exe"))
            {
                continue;
            }
            let (Some(full), Some(file)) =
                (path.to_str(), path.file_name().and_then(|n| n.to_str()))
            else {
                continue;
            };
            targets.insert(normalized(full), item.name.clone());
            files.insert(file.to_lowercase());
        }
        let mut instances = Vec::new();
        let failure = || format!("无法读取运行中的应用。\n{}", io::Error::last_os_error());
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snapshot == INVALID_HANDLE_VALUE {
                return Err(failure());
            }
            let snapshot = Handle(snapshot);
            let mut row = PROCESSENTRY32W {
                dwSize: size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            if Process32FirstW(snapshot.0, &mut row) == 0 {
                return Err(failure());
            }
            loop {
                let pid = row.th32ProcessID;
                let name = row.szExeFile.split(|v| *v == 0).next().unwrap_or_default();
                if pid != GetCurrentProcessId()
                    && files.contains(&String::from_utf16_lossy(name).to_lowercase())
                    && let Some(instance) = Instance::identify(pid, &user, &targets)
                {
                    instances.push(instance);
                }
                if Process32NextW(snapshot.0, &mut row) == 0 {
                    if GetLastError() != ERROR_NO_MORE_FILES {
                        return Err(failure());
                    }
                    break;
                }
            }
        }
        Ok(Self { instances })
    }

    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<_> = self
            .instances
            .iter()
            .filter(|p| p.running())
            .map(|p| p.name.clone())
            .collect();
        names.sort();
        names.dedup();
        names
    }

    fn wait(&mut self, timeout: Duration) {
        let end = Instant::now() + timeout;
        loop {
            self.instances.retain(Instance::running);
            if self.instances.is_empty() || Instant::now() >= end {
                return;
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    pub fn request_close(&mut self) {
        struct Windows<'a> {
            instances: &'a [Instance],
            sent: bool,
        }
        // EnumWindows calls back synchronously while the borrow is live.
        unsafe extern "system" fn close(window: HWND, data: LPARAM) -> i32 {
            unsafe {
                let state = &mut *(data as *mut Windows<'_>);
                let mut pid = 0;
                if GetWindowThreadProcessId(window, &mut pid) != 0
                    && state.instances.iter().any(|p| p.pid == pid && p.running())
                    && GetWindow(window, GW_OWNER).is_null()
                    && PostMessageW(window, WM_CLOSE, 0, 0) != 0
                {
                    state.sent = true;
                }
            }
            1
        }
        let mut state = Windows {
            instances: &self.instances,
            sent: false,
        };
        unsafe {
            EnumWindows(Some(close), (&raw mut state) as LPARAM);
        }
        let timeout = if state.sent {
            Duration::from_secs(2)
        } else {
            Duration::ZERO
        };
        self.wait(timeout);
    }

    pub fn force_remaining(&mut self) {
        for instance in &self.instances {
            instance.force();
        }
        self.wait(Duration::from_millis(1200));
    }
}
