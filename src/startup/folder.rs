//! Read Startup folders without resolving shortcuts or following redirected paths.
use std::{
    ffi::OsString,
    fs::{self, Metadata},
    io,
    os::windows::{ffi::OsStringExt, fs::MetadataExt},
    path::{Component, Path, PathBuf, Prefix},
    ptr::null_mut,
};
use windows::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, MAX_PATH, RPC_E_CHANGED_MODE},
        Storage::FileSystem::{
            FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_REPARSE_POINT,
            FILE_ATTRIBUTE_SYSTEM, GetDriveTypeW,
        },
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoTaskMemFree, CoUninitialize, IPersistFile, STGM_READ,
            },
            Environment::ExpandEnvironmentStringsW,
            WindowsProgramming::{DRIVE_FIXED, DRIVE_RAMDISK, DRIVE_REMOVABLE},
        },
        UI::Shell::{
            FOLDERID_CommonStartup, FOLDERID_Startup, IShellLinkW, KF_FLAG_DONT_VERIFY,
            SHGetKnownFolderPath, SLGP_RAWPATH, ShellLink,
        },
    },
    core::{HRESULT, HSTRING, Interface, PCWSTR},
};

struct Apartment;

impl Apartment {
    fn enter() -> windows::core::Result<Option<Self>> {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if hr == RPC_E_CHANGED_MODE {
            // The caller already owns a different COM apartment on this thread.
            return Ok(None);
        }
        hr.ok()?;
        Ok(Some(Self))
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

pub(super) fn entries(common: bool) -> Result<Vec<(String, PathBuf)>, String> {
    let _apartment =
        Apartment::enter().map_err(|err| format!("无法初始化快捷方式读取器。{err}"))?;
    let id = if common {
        FOLDERID_CommonStartup
    } else {
        FOLDERID_Startup
    };
    // Don't create or access the folder until we know the returned path is local.
    let dir = unsafe {
        let raw = match SHGetKnownFolderPath(&id, KF_FLAG_DONT_VERIFY, None) {
            Ok(raw) => raw,
            Err(err)
                if [ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND]
                    .iter()
                    .any(|code| err.code() == HRESULT::from_win32(code.0)) =>
            {
                return Ok(Vec::new());
            }
            Err(err) => return Err(format!("无法定位启动文件夹。{err}")),
        };
        let path = PathBuf::from(OsString::from_wide(raw.as_wide()));
        CoTaskMemFree(Some(raw.0.cast()));
        path
    };
    match scan(&dir) {
        Ok(items) => Ok(items),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(err) => Err(format!("无法读取启动文件夹。{err}")),
    }
}

const REDIRECTED: u32 = FILE_ATTRIBUTE_REPARSE_POINT.0 | FILE_ATTRIBUTE_OFFLINE.0;

// Check each component before looking at its children. Checking only the
// final filename would still follow a junction to a remote or offline target.
pub(super) fn local_metadata(path: &Path) -> io::Result<Option<Metadata>> {
    let mut parts = path.components();
    let (Some(Component::Prefix(prefix)), Some(Component::RootDir)) = (parts.next(), parts.next())
    else {
        return Ok(None);
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return Ok(None);
    };
    let root = [letter as u16, b':' as u16, b'\\' as u16, 0];
    let kind = unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) };
    if !matches!(kind, DRIVE_FIXED | DRIVE_REMOVABLE | DRIVE_RAMDISK) {
        return Ok(None);
    }
    let mut current = PathBuf::from(OsString::from_wide(&root[..3]));
    let mut last = None;
    for part in parts {
        let Component::Normal(name) = part else {
            return Ok(None);
        };
        if name.as_encoded_bytes().contains(&b':') {
            return Ok(None);
        }
        current.push(name);
        let metadata = fs::symlink_metadata(&current)?;
        if metadata.file_attributes() & REDIRECTED != 0 {
            return Ok(None);
        }
        last = Some(metadata);
    }
    Ok(last)
}

fn shortcut_target(path: &Path) -> Option<PathBuf> {
    // Read the stored path only. Resolve() can search for moved targets,
    // contact network shares, display UI, and update shortcut data.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let file: IPersistFile = link.cast().ok()?;
        file.Load(&HSTRING::from(path), STGM_READ).ok()?;
        let mut raw = [0u16; MAX_PATH as usize];
        link.GetPath(&mut raw, null_mut(), SLGP_RAWPATH.0 as u32)
            .ok()?;
        if raw[0] == 0 || !raw.contains(&0) {
            return None;
        }
        let mut expanded = vec![0; 32768];
        let len = ExpandEnvironmentStringsW(PCWSTR(raw.as_ptr()), Some(&mut expanded)) as usize;
        if len < 2 || len > expanded.len() {
            return None;
        }
        Some(OsString::from_wide(&expanded[..len - 1]).into())
    }
}

fn visible_file(info: &Metadata) -> bool {
    let skip = REDIRECTED | FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0;
    info.is_file() && info.file_attributes() & skip == 0
}

fn scan(dir: &Path) -> io::Result<Vec<(String, PathBuf)>> {
    let mut items = Vec::new();
    if !local_metadata(dir)?.is_some_and(|info| info.is_dir()) {
        return Ok(items);
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let path = entry.path();
        let ext = path.extension().unwrap_or_default();
        if !entry.metadata().is_ok_and(|info| visible_file(&info)) {
            continue;
        }
        if ext.eq_ignore_ascii_case("exe") {
            items.push((name, path));
        } else if ext.eq_ignore_ascii_case("lnk")
            && let Some(target) = shortcut_target(&path)
            && target
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
            && let Ok(Some(info)) = local_metadata(&target)
            && visible_file(&info)
        {
            items.push((name, target));
        }
    }
    Ok(items)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_relative_unc_and_device_names_before_filesystem_access() {
        for path in [
            r"app.exe",
            r"C:app.exe",
            r"\app.exe",
            r"\\server\share\app.exe",
            r"\\?\C:\app.exe",
        ] {
            assert!(local_metadata(Path::new(path)).unwrap().is_none());
        }
    }

    #[test]
    fn local_shortcuts_preserve_the_original_name_and_ignore_arguments() {
        use std::os::windows::fs::OpenOptionsExt;

        let _apartment = Apartment::enter().unwrap();
        let dir = std::env::temp_dir().join(format!("WinTools-folder-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let app = dir.join("App.EXE");
        let shortcut = dir.join("测试.LnK");
        let other = dir.join("desktop.ini");
        let broken = dir.join("broken.lnk");
        let hidden = dir.join("hidden.exe");
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .attributes(FILE_ATTRIBUTE_HIDDEN.0)
            .open(&hidden)
            .unwrap();
        for path in [&app, &other, &broken] {
            fs::File::create_new(path).unwrap();
        }
        // Only create a test fixture in this private temporary directory.
        unsafe {
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            link.SetPath(&HSTRING::from(app.as_path())).unwrap();
            link.SetArguments(&HSTRING::from("--quiet")).unwrap();
            let file: IPersistFile = link.cast().unwrap();
            file.Save(&HSTRING::from(shortcut.as_path()), false)
                .unwrap();
        }
        // TEMP can contain an 8.3 alias which the Shell expands in a shortcut.
        let expected = app.canonicalize().unwrap();
        let mut actual = scan(&dir).unwrap();
        for (_, path) in &mut actual {
            *path = path.canonicalize().unwrap();
        }
        for path in [&app, &shortcut, &other, &broken, &hidden] {
            fs::remove_file(path).unwrap();
        }
        fs::remove_dir(dir).unwrap();
        actual.sort();
        assert_eq!(
            actual,
            [
                ("App.EXE".into(), expected.clone()),
                ("测试.LnK".into(), expected)
            ]
        );
    }
}
