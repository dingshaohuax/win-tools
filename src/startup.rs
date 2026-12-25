//! Logon applications only. Never create, move, or delete a Run command or a
//! shortcut. StartupApproved is a separate, per-source Windows preference.
mod folder;
mod program;

use std::{
    collections::HashSet,
    hash::{DefaultHasher, Hash, Hasher},
    io,
    path::PathBuf,
};
use windows_sys::Win32::{
    Foundation::FILETIME, System::SystemInformation::GetSystemTimeAsFileTime,
};
use winreg::{RegKey, RegValue, enums::*, transaction::Transaction, types::FromRegValue};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";
const CHANGED: &str = "自启项已变化，请检查刷新后的列表再操作。";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Source {
    UserRun,
    MachineRun,
    MachineRun32,
    UserFolder,
    CommonFolder,
}

const SOURCES: [Source; 5] = [
    Source::UserRun,
    Source::MachineRun,
    Source::MachineRun32,
    Source::UserFolder,
    Source::CommonFolder,
];

#[derive(Clone, Debug)]
pub struct Entry {
    pub id: String,
    pub source: Source,
    pub key_name: String,
    pub name: String,
    pub publisher: String,
    pub path: PathBuf,
    /// Unknown flags and nonstandard registry data are read-only.
    pub enabled: Option<bool>,
}

impl Source {
    pub fn machine(self) -> bool {
        !matches!(self, Self::UserRun | Self::UserFolder)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::UserRun => "注册表 · 当前用户",
            Self::MachineRun => "注册表 · 所有用户",
            Self::MachineRun32 => "32 位注册表 · 所有用户",
            Self::UserFolder => "启动文件夹 · 当前用户",
            Self::CommonFolder => "启动文件夹 · 所有用户",
        }
    }

    fn root(self) -> RegKey {
        RegKey::predef(if self.machine() {
            HKEY_LOCAL_MACHINE
        } else {
            HKEY_CURRENT_USER
        })
    }

    fn view(self) -> u32 {
        if self == Self::MachineRun32 {
            KEY_WOW64_32KEY
        } else {
            KEY_WOW64_64KEY
        }
    }

    fn approval_path(self) -> String {
        let key = match self {
            Self::MachineRun32 => "Run32",
            Self::UserRun | Self::MachineRun => "Run",
            Self::UserFolder | Self::CommonFolder => "StartupFolder",
        };
        format!(r"{APPROVED}\{key}")
    }

    fn scan(self, selected: Option<&str>) -> Result<Vec<Entry>, String> {
        let read_error = |e: io::Error| format!("无法读取自启项（{}）。\n{e}", self.label());
        let approval = optional(
            self.root()
                .open_subkey_with_flags(self.approval_path(), KEY_QUERY_VALUE | KEY_WOW64_64KEY),
        )
        .map_err(read_error)?;
        let mut items = Vec::new();
        let mut add = |key_name: String, path: PathBuf, command: &[u8]| -> Result<(), String> {
            // Opaque IDs still require enumerating the source, but only the
            // selected program needs filesystem, version and approval reads.
            let id = self.id(&key_name, &path, command);
            if selected.is_some_and(|target| target != id) {
                return Ok(());
            }
            let Some(app) = program::from_path(&path, &key_name) else {
                return Ok(());
            };
            let setting = match &approval {
                Some(key) => optional(key.get_raw_value(&key_name)).map_err(read_error)?,
                None => None,
            };
            items.push(Entry {
                id,
                source: self,
                key_name,
                name: app.name,
                publisher: app.publisher,
                path: app.path,
                enabled: flag(setting.as_ref()).map(|f| f & 1 == 0),
            });
            Ok(())
        };
        if matches!(self, Self::UserFolder | Self::CommonFolder) {
            for (name, path) in folder::entries(self.machine())? {
                add(name, path, &[])?;
            }
        } else if let Some(run) = optional(
            self.root()
                .open_subkey_with_flags(RUN, KEY_QUERY_VALUE | self.view()),
        )
        .map_err(read_error)?
        {
            for item in run.enum_values() {
                let (name, raw) = item.map_err(read_error)?;
                if name.trim().is_empty() || !matches!(raw.vtype, REG_SZ | REG_EXPAND_SZ) {
                    continue;
                }
                let command = String::from_reg_value(&raw).map_err(read_error)?;
                if let Some(path) = program::command_path(&command) {
                    add(name, path, &raw.bytes)?;
                }
            }
        }
        Ok(items)
    }

    // Ephemeral selection token for this binary. No paths, registry names or
    // arguments are accepted from the command line, even by the UAC helper.
    fn id(self, key: &str, path: &std::path::Path, command: &[u8]) -> String {
        let mut hash = DefaultHasher::new();
        (key, path, command).hash(&mut hash);
        format!("{}{:016x}", self as u8, hash.finish())
    }
}

fn optional<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

// An absent override is enabled. Keep the upper bits of known Windows flags
// intact and leave any unfamiliar format untouched.
fn flag(value: Option<&RegValue>) -> Option<u8> {
    let Some(value) = value else { return Some(2) };
    if value.vtype == REG_BINARY
        && value.bytes.len() == 12
        && matches!(value.bytes[..4], [2 | 3 | 6 | 7, 0, 0, 0])
    {
        Some(value.bytes[0])
    } else {
        None
    }
}

fn setting(current: u8, disabled: bool) -> RegValue {
    let mut bytes = vec![0; 12];
    bytes[0] = (current & !1) | u8::from(disabled);
    if disabled {
        let mut now = FILETIME::default();
        unsafe { GetSystemTimeAsFileTime(&mut now) };
        bytes[4..8].copy_from_slice(&now.dwLowDateTime.to_le_bytes());
        bytes[8..12].copy_from_slice(&now.dwHighDateTime.to_le_bytes());
    }
    RegValue {
        vtype: REG_BINARY,
        bytes,
    }
}

pub fn scan() -> Result<Vec<Entry>, String> {
    let mut entries = Vec::new();
    for source in SOURCES {
        entries.extend(source.scan(None)?);
    }
    // Stable order keeps the button under the pointer on the same application.
    entries.sort_by_cached_key(|e| (e.name.to_lowercase(), e.key_name.to_lowercase()));
    Ok(entries)
}

pub(crate) fn source_for(id: &str) -> Option<Source> {
    if id.len() != 17 || !id.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    SOURCES
        .get(id.as_bytes()[0].checked_sub(b'0')? as usize)
        .copied()
}

pub(crate) fn set_disabled(id: &str, disabled: bool) -> Result<(), String> {
    let source = source_for(id).ok_or(CHANGED)?;
    let matches = source.scan(Some(id))?;
    let [entry] = matches.as_slice() else {
        return Err(CHANGED.into());
    };
    if entry.enabled != Some(disabled) {
        return Err(CHANGED.into());
    }
    write_settings(&matches, disabled)
}

pub(crate) fn disable_all(ids: &[String]) -> Result<(), String> {
    // Never silently include an app that appeared after the user saw the list,
    // or apply a partial batch if a command or enabled state has changed.
    let entries: Vec<_> = scan()?
        .into_iter()
        .filter(|entry| entry.enabled == Some(true))
        .collect();
    let mut requested: HashSet<_> = ids.iter().collect();
    if ids.is_empty()
        || entries.len() != ids.len()
        || entries.iter().any(|entry| !requested.remove(&entry.id))
    {
        return Err(CHANGED.into());
    }
    write_settings(&entries, true)
}

fn write_settings(entries: &[Entry], disabled: bool) -> Result<(), String> {
    // A single transaction spans both hives and all StartupApproved subkeys.
    // An error before commit drops the transaction and discards every write.
    let error = |e: io::Error| format!("无法保存自启设置。\n{e}");
    let tx = Transaction::new().map_err(error)?;
    let expected = entries
        .iter()
        .map(|entry| stage(&tx, entry, disabled))
        .collect::<Result<Vec<_>, _>>()?;
    tx.commit().map_err(error)?;
    for (entry, expected) in entries.iter().zip(expected) {
        let saved = entry
            .source
            .root()
            .open_subkey_with_flags(
                entry.source.approval_path(),
                KEY_QUERY_VALUE | KEY_WOW64_64KEY,
            )
            .and_then(|key| key.get_raw_value(&entry.key_name));
        if !saved.is_ok_and(|raw| raw == expected) {
            return Err(format!(
                "自启设置已提交，但未能核实「{}」的状态，请刷新后检查。",
                entry.name
            ));
        }
    }
    Ok(())
}

fn stage(tx: &Transaction, entry: &Entry, disabled: bool) -> Result<RegValue, String> {
    let source = entry.source;
    let error = |e: io::Error| format!("无法更改「{}」的自启设置。\n{e}", entry.name);
    if !matches!(source, Source::UserFolder | Source::CommonFolder) {
        let run = source
            .root()
            .open_subkey_transacted_with_flags(RUN, tx, KEY_QUERY_VALUE | source.view())
            .map_err(error)?;
        let raw = run.get_raw_value(&entry.key_name).map_err(error)?;
        if !matches!(raw.vtype, REG_SZ | REG_EXPAND_SZ)
            || source.id(&entry.key_name, &entry.path, &raw.bytes) != entry.id
        {
            return Err(CHANGED.into());
        }
    }
    let (key, _) = source
        .root()
        .create_subkey_transacted_with_flags(
            source.approval_path(),
            tx,
            KEY_QUERY_VALUE | KEY_SET_VALUE | KEY_WOW64_64KEY,
        )
        .map_err(error)?;
    let old = optional(key.get_raw_value(&entry.key_name)).map_err(error)?;
    let current = flag(old.as_ref()).ok_or(CHANGED)?;
    if (current & 1 != 0) == disabled {
        return Err(CHANGED.into());
    }
    let next = setting(current, disabled);
    key.set_raw_value(&entry.key_name, &next).map_err(error)?;
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_flags_round_trip_and_unknown_formats_stay_read_only() {
        assert_eq!(flag(None), Some(2));
        for code in [2, 6] {
            let off = setting(code, true);
            assert_eq!(flag(Some(&off)), Some(code + 1));
            assert_ne!(&off.bytes[4..], &[0; 8]);
            let mut on = setting(code + 1, false);
            assert_eq!(flag(Some(&on)), Some(code));
            assert_eq!(&on.bytes[4..], &[0; 8]);
            on.bytes[0] = 9;
            assert_eq!(flag(Some(&on)), None);
            on.bytes[0] = code;
            on.bytes.pop();
            assert_eq!(flag(Some(&on)), None);
        }
    }

    #[test]
    fn same_name_in_different_sources_or_with_changed_command_is_distinct() {
        let path = std::path::Path::new(r"C:\apps\demo.exe");
        for source in SOURCES {
            let id = source.id("测试", path, b"auto");
            assert_eq!(source_for(&id), Some(source));
            assert_ne!(id, source.id("测试", path, b"changed"));
        }
        assert!(Source::MachineRun32.approval_path().ends_with(r"\Run32"));
        assert!(
            Source::CommonFolder
                .approval_path()
                .ends_with(r"\StartupFolder")
        );
    }
}
