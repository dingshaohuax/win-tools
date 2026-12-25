//! Inspect local executable files without running a command or loading a target DLL.
use super::folder;
use std::{
    path::{Path, PathBuf},
    ptr::null_mut,
};
use windows_sys::Win32::{
    Storage::FileSystem::{
        GetBinaryTypeW, GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
    },
    System::{
        Environment::ExpandEnvironmentStringsW,
        SystemInformation::GetSystemWindowsDirectoryW,
        WindowsProgramming::{SCS_32BIT_BINARY, SCS_64BIT_BINARY},
    },
};

#[derive(Debug)]
pub(super) struct Program {
    pub name: String,
    pub publisher: String,
    pub path: PathBuf,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn expand(s: &str) -> Option<String> {
    if s.contains('\0') || s.len() > 32_767 {
        return None;
    }
    if !s.contains('%') {
        return Some(s.to_owned());
    }
    let input = wide(s);
    let mut buffer = vec![0u16; 32_768];
    // The returned length includes the terminating NUL.
    let len = unsafe {
        ExpandEnvironmentStringsW(input.as_ptr(), buffer.as_mut_ptr(), buffer.len() as u32)
    } as usize;
    if len == 0 || len > buffer.len() {
        return None;
    }
    String::from_utf16(&buffer[..len - 1]).ok()
}

fn executable(command: &str) -> Option<&str> {
    let command = command.trim();
    if let Some(quoted) = command.strip_prefix('"') {
        let (path, rest) = quoted.split_once('"')?;
        return (rest.is_empty() || rest.starts_with(char::is_whitespace)).then_some(path);
    }
    // Some Run entries omit quotes even when the installation directory contains
    // spaces. Stop at the first .exe boundary, never search PATH or run a shell.
    command
        .match_indices(char::is_whitespace)
        .map(|(end, _)| &command[..end])
        .chain([command])
        .find(|s| {
            s.as_bytes()
                .last_chunk::<4>()
                .is_some_and(|ext| ext.eq_ignore_ascii_case(b".exe"))
        })
}

/// Parse only the Run string. The path is untrusted until checked by from_path.
pub(super) fn command_path(command: &str) -> Option<PathBuf> {
    Some(executable(&expand(command)?)?.replace('/', "\\").into())
}

fn windows_directory() -> Option<String> {
    let mut buffer = [0u16; 260];
    let n = unsafe { GetSystemWindowsDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) };
    if n == 0 || n as usize >= buffer.len() {
        return None;
    }
    String::from_utf16(&buffer[..n as usize]).ok()
}

fn local_executable(path: &str) -> Option<Vec<u16>> {
    // The shared metadata check rejects UNC paths, remote drives and
    // reparse points before any executable or version resource is read.
    if path.contains(['"', '*', '?', '\0'])
        || path.split('\\').any(|part| part.ends_with(['.', ' ']))
        || !Path::new(path).extension()?.eq_ignore_ascii_case("exe")
        || Path::new(&path.to_lowercase()).starts_with(windows_directory()?.to_lowercase())
        || !folder::local_metadata(Path::new(path)).ok()??.is_file()
    {
        return None;
    }
    let path = wide(path);
    let mut kind = 0;
    let ok = unsafe { GetBinaryTypeW(path.as_ptr(), &mut kind) };
    (ok != 0 && matches!(kind, SCS_32BIT_BINARY | SCS_64BIT_BINARY)).then_some(path)
}

#[derive(Default)]
struct Version {
    company: String,
    description: String,
    product: String,
}

const TRANSLATION: &str = r"\VarFileInfo\Translation";

fn query<'a>(data: &'a [u16], key: &str) -> Option<&'a [u16]> {
    let mut value = null_mut();
    let mut length = 0;
    // VerQueryValueW points into the input buffer. Check bounds before slicing.
    let ok = unsafe {
        VerQueryValueW(
            data.as_ptr().cast(),
            wide(key).as_ptr(),
            &mut value,
            &mut length,
        )
    };
    let offset = value.addr().checked_sub(data.as_ptr().addr())?;
    if ok == 0 || !offset.is_multiple_of(2) {
        return None;
    }
    // Translation lengths are bytes, whereas text lengths count UTF-16 units.
    let units = if key == TRANSLATION {
        length / 2
    } else {
        length
    };
    data.get(offset / 2..)?.get(..units as usize)
}

fn version(path: &[u16]) -> Option<Version> {
    // GetFileVersionInfoW reads resources. No LoadLibrary or shell extension
    // activation is needed, even when the executable has no version metadata.
    let size = unsafe { GetFileVersionInfoSizeW(path.as_ptr(), null_mut()) };
    if size == 0 || size > 1024 * 1024 {
        return None;
    }
    let mut data = vec![0u16; (size as usize).div_ceil(2)];
    if unsafe { GetFileVersionInfoW(path.as_ptr(), 0, size, data.as_mut_ptr().cast()) } == 0 {
        return None;
    }
    let (locales, _) = query(&data, TRANSLATION)
        .unwrap_or_default()
        .as_chunks::<2>();
    let field = |key: &str| {
        locales
            .iter()
            .copied()
            .chain([[0x0409, 0x04b0], [0x0804, 0x04b0], [0x0409, 0x04e4]])
            .find_map(|[language, codepage]| {
                let block = format!(r"\StringFileInfo\{language:04x}{codepage:04x}\{key}");
                let text = String::from_utf16_lossy(query(&data, &block)?);
                let text = text.trim_end_matches('\0').trim();
                (!text.is_empty()).then(|| text.to_owned())
            })
            .unwrap_or_default()
    };
    Some(Version {
        company: field("CompanyName"),
        description: field("FileDescription"),
        product: field("ProductName"),
    })
}

fn third_party(stem: &str, version: &Version) -> bool {
    !matches!(
        stem,
        "cmd"
            | "powershell"
            | "pwsh"
            | "rundll32"
            | "regsvr32"
            | "wscript"
            | "cscript"
            | "mshta"
            | "msiexec"
            | "explorer"
            | "svchost"
            | "securityhealthsystray"
    ) && !stem.starts_with("msedge")
        && !stem.starts_with("onedrive")
        && !version.company.to_ascii_lowercase().contains("microsoft")
        && !version.company.contains("微软")
        && !version
            .product
            .to_ascii_lowercase()
            .starts_with("microsoft ")
}

fn display_name<'a>(stem: &'a str, hint: &'a str, version: &'a Version) -> &'a str {
    match stem.to_ascii_lowercase().as_str() {
        "qq" | "qqnt" => "QQ",
        "thunder" | "thunderstart" => "迅雷",
        "baidunetdisk" | "baiduyunguanjia" => "百度网盘",
        "feishu" => "飞书",
        "corplink" => "飞连",
        "jianyingpro" | "jianyingprotray" => "剪映专业版",
        "icloudservices" => "iCloud 服务",
        "applephotostreams" => "iCloud 照片流",
        "iclouddrive" => "iCloud 云盘",
        "icloudphotos" => "iCloud 照片图库",
        "ituneshelper" => "iTunes 助手",
        "eppccmon" => "爱普生打印机连接检查",
        "eeventmanager" => "爱普生事件管理器",
        _ if !version.description.is_empty() => &version.description,
        _ if !version.product.is_empty() => &version.product,
        _ if hint.replace(' ', "").eq_ignore_ascii_case(stem) => hint,
        _ => stem,
    }
}

pub(super) fn from_path(path: &Path, name: &str) -> Option<Program> {
    let path = path.to_str()?.replace('/', "\\");
    let executable = local_executable(&path)?;
    let stem = Path::new(&path).file_stem()?.to_str()?;
    let version = version(&executable).unwrap_or_default();
    if !third_party(&stem.to_ascii_lowercase(), &version) {
        return None;
    }
    Some(Program {
        name: display_name(stem, name.trim(), &version).to_owned(),
        publisher: if version.company.is_empty() {
            "未知发布者".into()
        } else {
            version.company
        },
        path: path.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_spaces_and_ignores_arguments() {
        let path = r"C:\Program Files\测试 软件\Launcher.EXE";
        for command in [
            format!(r#"  "{path}" --silent "C:\Other.exe""#),
            format!(r#"{path} --silent "C:\Other.exe""#),
            path.to_owned(),
        ] {
            assert_eq!(executable(&command), Some(path));
        }
        assert_eq!(executable(r#""C:\broken.exe --silent"#), None);
        assert_eq!(
            executable(r"C:\Windows\cmd.exe /c C:\Apps\run.exe"),
            Some(r"C:\Windows\cmd.exe")
        );
        assert_eq!(executable(r"C:\Apps\Some.exe.bak"), None);
    }

    #[test]
    fn rejects_remote_relative_and_indirect_paths() {
        for path in [
            r"\\server\share\app.exe",
            r"//server/share/app.exe",
            r"\\?\UNC\server\share\app.exe",
            r"\\.\C:\Apps\app.exe",
            r"C:app.exe",
            r"app.exe",
            r"C:\app.exe:stream.exe",
            r"cmd /c C:\Apps\app.exe",
            r"%SystemRoot%\System32\cmd.exe /c C:\Apps\app.exe",
            "test\0.exe",
        ] {
            assert!(
                command_path(path)
                    .and_then(|p| from_path(&p, "app"))
                    .is_none()
            );
        }
    }

    #[test]
    fn expands_environment_and_reads_windows_resource_without_running_it() {
        let system = expand(r"%sYstEmRoOt%\System32\cmd.exe").unwrap();
        assert!(Path::new(&system).is_absolute());
        assert!(local_executable(&system).is_none());
        let cmd = format!(r"{}\System32\cmd.exe", windows_directory().unwrap());
        let info = version(&wide(&cmd)).unwrap();
        assert!(info.company.contains("Microsoft"));
        assert!(!third_party("other", &info));
        for stem in ["msedge", "onedrive", "rundll32"] {
            assert!(!third_party(stem, &Version::default()));
        }
    }

    #[test]
    fn local_executable_has_consistent_results_for_both_sources() {
        let path = std::env::current_exe().unwrap();
        let command = format!(r#""{}" --quiet"#, path.display());
        let run = from_path(&command_path(&command).unwrap(), "RunValue").unwrap();
        let folder = from_path(&path, "Shortcut.lnk").unwrap();
        assert_eq!(run.path, path);
        assert_eq!(run.name, folder.name);
        assert!(!run.publisher.is_empty());
        assert!(from_path(&path.join("missing.exe"), "Missing").is_none());
    }

    #[test]
    fn distinguishes_icloud_components_and_handles_missing_metadata() {
        let info = Version {
            product: "iCloud for Windows".into(),
            ..Version::default()
        };
        let names = [
            "iCloudServices",
            "iCloudPhotos",
            "iCloudDrive",
            "ApplePhotoStreams",
        ]
        .map(|stem| display_name(stem, "", &info));
        assert_eq!(
            names
                .into_iter()
                .collect::<std::collections::HashSet<_>>()
                .len(),
            4
        );
        assert_eq!(display_name("BaiduNetdisk", "", &info), "百度网盘");
        assert_eq!(
            display_name("SideloadlyDaemon", "Sideloadly Daemon", &Version::default()),
            "Sideloadly Daemon"
        );
        assert_eq!(
            display_name("ExampleApp", "auto_123", &Version::default()),
            "ExampleApp"
        );
    }
}
