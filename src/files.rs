//! Explorer preferences for the interactive user. Read and write only these
//! two DWORDs. Protected operating system files use a separate preference.
use std::io;
use winreg::{RegKey, enums::*};

const ADVANCED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setting {
    Hidden,
    Extensions,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    pub show_hidden: bool,
    pub show_extensions: bool,
}

impl Setting {
    fn name(self) -> &'static str {
        match self {
            Self::Hidden => "Hidden",
            Self::Extensions => "HideFileExt",
        }
    }

    fn value(self, show: bool) -> u32 {
        match (self, show) {
            (Self::Hidden, false) => 2,
            (Self::Extensions, true) => 0,
            _ => 1,
        }
    }

    fn read(self, key: &RegKey) -> Result<bool, String> {
        let raw = match key.get_raw_value(self.name()) {
            Ok(raw) => raw,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(access_error(e)),
        };
        if raw.vtype == REG_DWORD {
            for show in [true, false] {
                if raw.bytes == self.value(show).to_le_bytes() {
                    return Ok(show);
                }
            }
        }
        Err(format!(
            "无法识别 {} 的值，请在文件资源管理器中检查文件夹选项。",
            self.name()
        ))
    }
}

fn access_error(e: io::Error) -> String {
    format!("无法访问当前用户的文件显示设置。\n{e}")
}

pub fn read() -> Result<Settings, String> {
    let key =
        match RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(ADVANCED, KEY_QUERY_VALUE) {
            Ok(key) => key,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Settings::default()),
            Err(e) => return Err(access_error(e)),
        };
    Ok(Settings {
        show_hidden: Setting::Hidden.read(&key)?,
        show_extensions: Setting::Extensions.read(&key)?,
    })
}

pub fn set(setting: Setting, show: bool) -> Result<(), String> {
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER)
        .create_subkey_with_flags(ADVANCED, KEY_QUERY_VALUE | KEY_SET_VALUE)
        .map_err(access_error)?;
    if setting.read(&key)? != show {
        key.set_value(setting.name(), &setting.value(show))
            .map_err(access_error)?;
        if setting.read(&key)? != show {
            return Err("文件显示设置已变化，请刷新后重试。".into());
        }
    }
    Ok(())
}
