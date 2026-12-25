//! Only the requested write goes through UAC. Neither paths nor registry values
//! are accepted on the command line. The elevated process repeats discovery.
use crate::{arrows, files, namespace, network, startup};
use std::{
    collections::HashSet,
    io,
    mem::size_of,
    os::windows::ffi::OsStrExt,
    ptr::{null, null_mut},
};
use windows::core::GUID;
use windows_sys::{
    Win32::{
        Foundation::*,
        Security::*,
        System::{Com::*, Threading::*},
        UI::{Shell::*, WindowsAndMessaging::SW_SHOWNORMAL},
    },
    core::w,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Arrow,
    Entries(Vec<String>),
    Startup(String),
    DisableAllStartup(Vec<String>),
    Network(network::Kind, Vec<GUID>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub target: Target,
    pub hide: bool,
}

// Validate every token before interpolating any of them into UAC arguments.
fn batch_needs_admin(ids: &[String], hide: bool) -> Result<bool, String> {
    if !hide || ids.is_empty() {
        return Err("批量禁用请求无效。".into());
    }
    let mut seen = HashSet::new();
    let mut admin = false;
    for id in ids {
        let source = startup::source_for(id).ok_or("自启项标识无效。")?;
        if !seen.insert(id) {
            return Err("批量禁用请求包含重复的自启项。".into());
        }
        admin |= source.machine();
    }
    Ok(admin)
}

impl Request {
    fn arguments(&self, user: &str) -> String {
        let change = if self.hide { "hide" } else { "restore" };
        let target = match &self.target {
            Target::Arrow => "arrow".into(),
            Target::Entries(ids) => format!("entries {}", ids.join(" ")),
            Target::Startup(id) => format!("startup {id}"),
            Target::DisableAllStartup(ids) => format!("startup-all {}", ids.join(" ")),
            Target::Network(kind, ids) => {
                let group = match kind {
                    network::Kind::Wired => "wired",
                    network::Kind::Wireless => "wireless",
                };
                let ids = ids.iter().map(|id| format!("{id:?}")).collect::<Vec<_>>();
                format!("network {group} {}", ids.join(" "))
            }
        };
        format!("--apply {user} {change} {target}")
    }

    fn parse(args: &[String], user: &str) -> Result<Self, String> {
        let [flag, sid, change, target, ids @ ..] = args else {
            return Err("启动参数无效。".into());
        };
        if flag != "--apply" || !matches!(change.as_str(), "hide" | "restore") {
            return Err("操作无效。".into());
        }
        let target = match target.as_str() {
            "arrow" if ids.is_empty() => Target::Arrow,
            "network" => {
                let [group, ids @ ..] = ids else {
                    return Err("缺少网卡类型。".into());
                };
                let kind = match group.as_str() {
                    "wired" => network::Kind::Wired,
                    "wireless" => network::Kind::Wireless,
                    _ => return Err("网卡类型无效。".into()),
                };
                let ids = ids
                    .iter()
                    .map(|s| GUID::try_from(s.as_str()).map_err(|_| "网卡标识无效。"))
                    .collect::<Result<Vec<_>, _>>()?;
                if ids.is_empty() || !ids.windows(2).all(|w| w[0].to_u128() < w[1].to_u128()) {
                    return Err("网卡列表无效。".into());
                }
                Target::Network(kind, ids)
            }
            "startup"
                if ids.len() == 1 && startup::source_for(&ids[0]).is_some_and(|s| s.machine()) =>
            {
                Target::Startup(ids[0].clone())
            }
            "startup-all" if batch_needs_admin(ids, change == "hide")? => {
                Target::DisableAllStartup(ids.to_vec())
            }
            "entries" if !ids.is_empty() && ids.iter().all(|id| namespace::valid_clsid(id)) => {
                if sid != user {
                    return Err(
                        "管理员账户与当前用户不同，未修改快捷入口。请使用同一账户授权。".into(),
                    );
                }
                Target::Entries(ids.to_vec())
            }
            _ => return Err("目标无效。".into()),
        };
        if matches!(target, Target::Startup(_) | Target::DisableAllStartup(_)) && sid != user {
            return Err("请使用同一账户授权，未更改自启设置。".into());
        }
        Ok(Self {
            target,
            hide: change == "hide",
        })
    }

    fn apply(&self) -> Result<(), String> {
        let _lock = WriteLock::acquire()?;
        match &self.target {
            Target::Arrow if self.hide => arrows::hide(),
            Target::Arrow => arrows::restore(),
            Target::Network(kind, ids) => network::set_enabled(*kind, ids, !self.hide),
            Target::Startup(id) => startup::set_disabled(id, self.hide),
            Target::DisableAllStartup(ids) => startup::disable_all(ids),
            Target::Entries(ids) => {
                // Revalidate the requested IDs against the registry without
                // loading shell extensions inside the elevated helper.
                let inventory = namespace::selected_registrations(ids)?;
                let selected = ids
                    .iter()
                    .map(|id| {
                        inventory
                            .iter()
                            .find(|entry| &entry.id == id)
                            .ok_or("入口列表已变化，请刷新后重试。")
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let errors: Vec<_> = selected
                    .iter()
                    .filter_map(|entry| {
                        namespace::set_hidden(&entry.id, self.hide)
                            .err()
                            .map(|e| format!("{}：{e}", entry.name))
                    })
                    .collect();
                if errors.is_empty() {
                    Ok(())
                } else {
                    Err(format!(
                        "以下入口未能完成操作，请检查刷新后的列表。\n\n{}",
                        errors.join("\n")
                    ))
                }
            }
        }
    }
}

struct WriteLock(HANDLE);
impl WriteLock {
    fn acquire() -> Result<Self, String> {
        // A named, unowned handle lives until the writer has committed or exited.
        unsafe {
            SetLastError(ERROR_SUCCESS);
            let lock = CreateMutexW(null(), 0, w!("Local\\WinTools.ExplorerSettings.Write"));
            if lock.is_null() {
                return Err(io::Error::last_os_error().to_string());
            }
            let lock = Self(lock);
            if GetLastError() == ERROR_ALREADY_EXISTS {
                Err("另一项更改正在进行，请稍后再试。".into())
            } else {
                Ok(lock)
            }
        }
    }
}
impl Drop for WriteLock {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

fn user_id() -> Result<String, String> {
    // TOKEN_USER and its inline SID fit in this pointer-aligned buffer.
    unsafe {
        let mut token = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err("无法获取当前用户。".into());
        }
        let mut buf = [0usize; 64];
        let mut len = 0;
        let ok = GetTokenInformation(
            token,
            TokenUser,
            buf.as_mut_ptr().cast(),
            size_of_val(&buf) as u32,
            &mut len,
        );
        CloseHandle(token);
        if ok == 0 {
            return Err("无法确认当前用户。".into());
        }
        let sid = (*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        let bytes = std::slice::from_raw_parts(sid.cast::<u8>(), GetLengthSid(sid) as usize);
        Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
    }
}

pub fn helper(args: &[String]) -> Result<(), String> {
    if unsafe { IsUserAnAdmin() } == 0 {
        return Err("请在 WinTools 界面中执行操作。".into());
    }
    Request::parse(args, &user_id()?)?.apply()
}

pub enum Outcome {
    Completed,
    Unchanged,
    Cancelled,
    Reported,
}

// Runs on a worker so the UI stays responsive throughout the UAC prompt.
pub fn execute(request: &Request, admin: bool, owner: usize) -> Result<Outcome, String> {
    let admin = match &request.target {
        Target::DisableAllStartup(ids) => batch_needs_admin(ids, request.hide)? && admin,
        _ => admin,
    };
    if !admin || unsafe { IsUserAnAdmin() } != 0 {
        request.apply()?;
        return Ok(Outcome::Completed);
    }
    let exe: Vec<u16> = std::env::current_exe()
        .map_err(|e| e.to_string())?
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect();
    let args: Vec<u16> = request
        .arguments(&user_id()?)
        .encode_utf16()
        .chain([0])
        .collect();
    // Both wide strings remain live until ShellExecuteExW returns.
    unsafe {
        let hr = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            hwnd: owner as HWND,
            lpVerb: w!("runas"),
            lpFile: exe.as_ptr(),
            lpParameters: args.as_ptr(),
            nShow: SW_SHOWNORMAL,
            ..Default::default()
        };
        let result = ShellExecuteExW(&mut info);
        let err = io::Error::last_os_error();
        if hr >= 0 {
            CoUninitialize();
        }
        if result == 0 {
            return if err.raw_os_error() == Some(ERROR_CANCELLED as i32) {
                Ok(Outcome::Cancelled)
            } else {
                Err(format!("无法申请管理员权限。{err}"))
            };
        }
        let mut code = 1;
        let done = WaitForSingleObject(info.hProcess, INFINITE) == WAIT_OBJECT_0
            && GetExitCodeProcess(info.hProcess, &mut code) != 0;
        CloseHandle(info.hProcess);
        match (done, code) {
            (true, 0) => Ok(Outcome::Completed),
            (true, 1) => Ok(Outcome::Reported),
            _ => Err("无法确认操作结果，请刷新并检查当前状态。".into()),
        }
    }
}

/// File visibility is per-user. This path never goes through the UAC helper.
pub fn set_file_display(setting: files::Setting, show: bool) -> Result<Outcome, String> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
    };
    let _lock = WriteLock::acquire()?;
    files::set(setting, show)?;
    // Invalidate Explorer's cached folder options without closing windows.
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            w!("ShellState") as LPARAM,
            SMTO_ABORTIFHUNG,
            200,
            null_mut(),
        );
    }
    refresh_folder(&windows::Win32::UI::Shell::FOLDERID_Desktop);
    Ok(Outcome::Completed)
}

pub fn refresh_shell() {
    // Never force-close Explorer or the user's open folder windows.
    unsafe {
        SHChangeNotify(
            SHCNE_ASSOCCHANGED as i32,
            SHCNF_IDLIST | SHCNF_FLUSHNOWAIT,
            null(),
            null(),
        );
    }
}

/// A namespace change belongs to This PC. Do not flush the desktop's icon
/// cache or broadcast a system-wide file association change for a single row.
pub fn refresh_computer() {
    refresh_folder(&windows::Win32::UI::Shell::FOLDERID_ComputerFolder);
}

fn refresh_folder(folder: &windows::core::GUID) {
    use windows::Win32::UI::Shell as shell;
    unsafe {
        let hr = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
        if hr < 0 {
            return;
        }
        if let Ok(pidl) = shell::SHGetKnownFolderIDList(folder, 0, None) {
            shell::SHChangeNotify(
                shell::SHCNE_UPDATEDIR,
                shell::SHCNF_IDLIST | shell::SHCNF_FLUSHNOWAIT,
                Some(pidl.cast()),
                None,
            );
            CoTaskMemFree(pidl.cast());
        }
        CoUninitialize();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helper_accepts_only_typed_requests() {
        let user = user_id().unwrap();
        for target in [
            Target::Arrow,
            Target::Network(network::Kind::Wired, vec![GUID::from_u128(1)]),
            Target::Network(
                network::Kind::Wireless,
                vec![GUID::from_u128(1), GUID::from_u128(2)],
            ),
            Target::Entries(vec!["{679F137C-3162-45DA-BE3C-2F9C3D093F64}".into()]),
            Target::Startup("1aabbccdd11223344".into()),
            Target::DisableAllStartup(vec![
                "0aabbccdd11223344".into(),
                "2aabbccdd11223344".into(),
                "3aabbccdd11223344".into(),
                "4aabbccdd11223344".into(),
            ]),
        ] {
            let request = Request { target, hide: true };
            let args: Vec<_> = request
                .arguments(&user)
                .split_whitespace()
                .map(String::from)
                .collect();
            assert_eq!(Request::parse(&args, &user).unwrap(), request);
            if !matches!(request.target, Target::Arrow | Target::Network(..)) {
                assert!(Request::parse(&args, "other").is_err());
            }
        }
        for line in [
            "--apply u restore entries ..\\Shell",
            "--apply u hide arrow extra",
            "--apply u erase arrow",
            "--apply u hide network",
            "--apply u restore network wireless",
            "--apply u hide network all 679F137C-3162-45DA-BE3C-2F9C3D093F64",
            "--apply u hide network wired Ethernet",
            "--apply u hide network wired 679F137C-3162-45DA-BE3C-2F9C3D093F64 extra",
            "--apply u restore network wireless 679F137C-3162-45DA-BE3C-2F9C3D093F64 679F137C-3162-45DA-BE3C-2F9C3D093F64",
            "--apply u hide entries",
            "--apply u hide startup C:\\Temp\\app.exe",
            "--apply u restore startup 0aabbccdd11223344",
            "--apply u hide startup 1aabbccdd11223344 x",
            "--apply u hide startup-all",
            "--apply u hide startup-all 0aabbccdd11223344 3aabbccdd11223344",
            "--apply u restore startup-all 1aabbccdd11223344",
            "--apply u hide startup-all 1aabbccdd11223344 1aabbccdd11223344",
            "--apply u hide startup-all 1aabbccdd11223344 5aabbccdd11223344",
            "--apply u hide startup-all 1aabbccdd11223344 C:\\Temp\\app.exe",
        ] {
            let args: Vec<_> = line.split_whitespace().map(String::from).collect();
            assert!(Request::parse(&args, "u").is_err());
        }
    }
}
