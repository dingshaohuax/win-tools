//! Only manage third-party junctions directly under "This PC". Explorer expects
//! a CLSID as the key name. Renaming the key preserves all values, subkeys and
//! permissions in place, including values we do not understand.

mod shell;

use std::{
    collections::{BTreeMap, HashSet},
    io,
};
use windows::core::GUID;
use winreg::{
    RegKey,
    enums::{
        HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_READ, KEY_WOW64_32KEY,
        KEY_WOW64_64KEY, KEY_WRITE,
    },
};

const PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\MyComputer\NameSpace";
const BACKUP: &str = "WinTools.Disabled.";
const BAIDU: &str = "{679F137C-3162-45DA-BE3C-2F9C3D093F64}";
const THUNDER: &str = "{67486EAA-ED7F-4F84-82EB-26F23F57D690}";

// Built-in folders stay off limits even if their display names were customized.
const SYSTEM_FOLDERS: &[&str] = &[
    "{20D04FE0-3AEA-1069-A2D8-08002B30309D}", // This PC
    "{B4BFCC3A-DB2C-424C-B029-7FE99A87C641}", // Desktop
    "{0DB7E03F-FC29-4DC6-9020-FF41B59E513A}", // 3D Objects
    "{374DE290-123F-4565-9164-39C4925E467B}", // Downloads
    "{088E3905-0323-4B02-9826-5D99428E115F}",
    "{A8CDFF1C-4878-43BE-B5FD-F8091C1C60D0}", // Documents
    "{D3162B92-9365-467A-956B-92703ACA08AF}",
    "{3ADD1653-EB32-4CB0-BBD7-DFA0ABB5ACCA}", // Pictures
    "{24AD3AD4-A569-4530-98E1-AB02F9417AA8}",
    "{1CF1260C-4DD0-4EBB-811F-33C572699FDE}", // Music
    "{3DFDF296-DBEC-4FB4-81D1-6A3438BCF4DE}",
    "{A0953C92-50DC-43BF-BE83-3742FED03C9C}", // Videos
    "{F86FA3AB-70D2-4FC7-9C99-FCBF05467F3A}",
];

#[derive(Clone, Debug)]
pub struct Entry {
    pub id: String,
    pub name: String,
    /// No remaining visible registration is available to hide.
    pub hidden: bool,
    /// Includes entries hidden in only some views.
    pub can_restore: bool,
    pub requires_admin: bool,
}

// HKCU\Software\...\Explorer is shared under WOW64. Only HKLM needs two passes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Scope {
    User,
    Machine64,
    Machine32,
}

impl Scope {
    fn root(self) -> RegKey {
        RegKey::predef(if self == Self::User {
            HKEY_CURRENT_USER
        } else {
            HKEY_LOCAL_MACHINE
        })
    }

    fn view(self) -> u32 {
        match self {
            Self::User => 0,
            Self::Machine64 => KEY_WOW64_64KEY,
            Self::Machine32 => KEY_WOW64_32KEY,
        }
    }

    fn open(self, access: u32) -> io::Result<RegKey> {
        self.root()
            .open_subkey_with_flags(PATH, access | self.view())
    }

    fn error(self, err: io::Error) -> String {
        let location = match self {
            Self::User => "当前用户",
            Self::Machine64 => "所有用户（64 位）",
            Self::Machine32 => "所有用户（32 位）",
        };
        if err.kind() == io::ErrorKind::PermissionDenied {
            format!("{location}的入口权限不足，请以管理员身份运行后重试。")
        } else {
            format!("无法访问{location}的入口。{err}")
        }
    }
}

struct Registration {
    scope: Scope,
    // Preserve the original casing for restoration, even across different views.
    clsid: String,
    hidden: bool,
    name: Option<&'static str>,
}

pub(crate) fn valid_clsid(id: &str) -> bool {
    id.len() == 38
        && id.bytes().enumerate().all(|(i, b)| match i {
            0 => b == b'{',
            37 => b == b'}',
            9 | 14 | 19 | 24 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

fn candidate<'a>(key: &'a str, selected: Option<&[String]>) -> Option<(&'a str, String)> {
    let clsid = key.strip_prefix(BACKUP).unwrap_or(key);
    if !valid_clsid(clsid) {
        return None;
    }
    // Filter enumerated names before opening any item or querying its class.
    // A requested ID is never interpreted as a registry path.
    if selected.is_some_and(|ids| !ids.iter().any(|id| id.eq_ignore_ascii_case(clsid))) {
        return None;
    }
    let id = clsid.to_ascii_uppercase();
    (!SYSTEM_FOLDERS.contains(&id.as_str())).then_some((clsid, id))
}

fn known_id(id: &str) -> Option<&'static str> {
    match id {
        BAIDU => Some("百度网盘"),
        THUNDER => Some("迅雷下载"),
        "{D5BE1ADA-C1D3-4DF9-9317-95D61C28F6FA}" => Some("123云盘"),
        "{F0D63F85-37EC-4097-B30D-61B4A8917118}" => Some("iCloud 照片"),
        _ => None,
    }
}

// Apps can generate different CLSIDs between releases. Accept exact, known
// product names only. An arbitrary shell extension must never enter a bulk edit.
fn known_label(label: &str) -> Option<&'static str> {
    let compact = label
        .split_whitespace()
        .collect::<String>()
        .to_ascii_lowercase();
    match compact.as_str() {
        "百度网盘" | "百度云管家" | "baidunetdisk" | "baiduyunguanjia" => Some("百度网盘"),
        "迅雷" | "迅雷下载" | "thunderdownload" | "xunlei" => Some("迅雷下载"),
        "迅雷云盘" => Some("迅雷云盘"),
        "123云盘" | "123网盘" => Some("123云盘"),
        "icloud照片" | "icloudphotos" => Some("iCloud 照片"),
        "icloud云盘" | "iclouddrive" => Some("iCloud 云盘"),
        "夸克网盘" | "quarkpan" => Some("夸克网盘"),
        "阿里云盘" | "aliyundrive" => Some("阿里云盘"),
        "腾讯微云" | "微云" | "weiyun" => Some("腾讯微云"),
        "wps云盘" | "wps网盘" | "wps文档" => Some("WPS 云盘"),
        "115网盘" | "115云盘" => Some("115 网盘"),
        "天翼云盘" => Some("天翼云盘"),
        "中国移动云盘" | "和彩云" => Some("中国移动云盘"),
        "360安全云盘" | "360云盘" => Some("360 安全云盘"),
        "坚果云" | "nutstore" => Some("坚果云"),
        "腾讯视频" => Some("腾讯视频"),
        "酷我音乐" => Some("酷我音乐"),
        _ => None,
    }
}

fn label(key: RegKey) -> Option<&'static str> {
    known_label(&key.get_value::<String, _>("").ok()?)
}

fn identify(scope: Scope, parent: &RegKey, key: &str, id: &str) -> Option<&'static str> {
    if let Some(name) = known_id(id) {
        return Some(name);
    }
    let item = parent
        .open_subkey_with_flags(key, KEY_QUERY_VALUE | scope.view())
        .ok()?;
    if item.get_raw_value("HiddenByDefault").is_ok() {
        return None;
    }
    if let Some(name) = label(item) {
        return Some(name);
    }
    // Look up missing display names in the same hive, never use a per-user
    // override to decide whether a machine-wide key can be edited.
    let class_path = format!(r"Software\Classes\CLSID\{id}");
    let class_name = |view| {
        let clsid = scope
            .root()
            .open_subkey_with_flags(&class_path, KEY_QUERY_VALUE | view)
            .ok()?;
        label(clsid)
    };
    if scope == Scope::User {
        class_name(KEY_WOW64_64KEY).or_else(|| class_name(KEY_WOW64_32KEY))
    } else {
        class_name(scope.view())
    }
}

fn inventory(selected: Option<&[String]>) -> Result<BTreeMap<String, Vec<Registration>>, String> {
    let mut groups: BTreeMap<String, Vec<Registration>> = BTreeMap::new();
    if matches!(selected, Some([])) {
        return Ok(groups);
    }
    for scope in [Scope::User, Scope::Machine64, Scope::Machine32] {
        let parent = match scope.open(KEY_READ) {
            Ok(parent) => parent,
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            Err(err) => return Err(scope.error(err)),
        };
        for key in parent.enum_keys() {
            let key = key.map_err(|err| scope.error(err))?;
            let Some((clsid, id)) = candidate(&key, selected) else {
                continue;
            };
            let name = identify(scope, &parent, &key, &id);
            groups.entry(id).or_default().push(Registration {
                scope,
                clsid: clsid.to_owned(),
                hidden: key != clsid,
                name,
            });
        }
    }
    groups.retain(|_, rows| common_name(rows).is_some());
    Ok(groups)
}

// Reject ambiguous registrations across hives/views, even when the user
// registration alone would be eligible.
fn common_name(rows: &[Registration]) -> Option<&'static str> {
    let name = rows.first()?.name?;
    rows.iter().all(|r| r.name == Some(name)).then_some(name)
}

fn summarize(id: String, rows: &[Registration]) -> Entry {
    Entry {
        id,
        name: rows[0]
            .name
            .expect("inventory only includes known entries")
            .to_owned(),
        hidden: rows.iter().all(|r| r.hidden),
        can_restore: rows.iter().any(|r| r.hidden),
        requires_admin: rows.iter().any(|r| r.scope != Scope::User),
    }
}

/// Registration and backup metadata for the writer. The presence of a key
/// alone is not evidence that Windows displays the corresponding item.
pub fn registrations() -> Result<Vec<Entry>, String> {
    registrations_for(None)
}

pub(crate) fn selected_registrations(ids: &[String]) -> Result<Vec<Entry>, String> {
    registrations_for(Some(ids))
}

fn registrations_for(selected: Option<&[String]>) -> Result<Vec<Entry>, String> {
    let mut entries: Vec<_> = inventory(selected)?
        .into_iter()
        .map(|(id, rows)| summarize(id, &rows))
        .collect();
    entries.sort_by_key(|entry| match entry.name.as_str() {
        "百度网盘" => 0,
        "迅雷下载" => 1,
        _ => 2,
    });
    Ok(entries)
}

/// Use a fresh Shell enumeration for the list, including the source of bulk
/// actions. Only our own disabled registrations may be offered for recovery.
pub fn scan() -> Result<Vec<Entry>, String> {
    with_visibility(registrations()?)
}

/// Recheck only the affected entries after an edit. A removed or no longer
/// visible registration without a backup is omitted from the result.
pub fn scan_selected(ids: &[String]) -> Result<Vec<Entry>, String> {
    with_visibility(selected_registrations(ids)?)
}

fn with_visibility(entries: Vec<Entry>) -> Result<Vec<Entry>, String> {
    if entries.is_empty() {
        return Ok(entries);
    }
    let visible = shell::visible_ids()
        .map_err(|e| format!("无法读取“此电脑”当前显示的项目，请刷新后重试。\n{e}"))?;
    Ok(listed_entries(entries, &visible))
}

fn listed_entries(mut entries: Vec<Entry>, visible: &HashSet<GUID>) -> Vec<Entry> {
    entries.retain_mut(|entry| {
        if shell_contains(visible, &entry.id) {
            return true;
        }
        if entry.can_restore {
            entry.hidden = true;
        }
        entry.can_restore
    });
    entries
}

fn shell_contains(visible: &HashSet<GUID>, id: &str) -> bool {
    valid_clsid(id) && GUID::try_from(&id[1..37]).is_ok_and(|id| visible.contains(&id))
}

/// Validate the selection in the interactive user's Shell immediately before
/// requesting a write. The list may have changed since the page was opened.
pub fn verify_visible(ids: &[String]) -> Result<(), String> {
    let visible = shell::visible_ids().map_err(|e| format!("无法核对“此电脑”的当前入口。\n{e}"))?;
    if ids.iter().all(|id| shell_contains(&visible, id)) {
        Ok(())
    } else {
        Err("“此电脑”的入口已变化，本次未隐藏任何项目。请检查刷新后的列表。".into())
    }
}

fn changes(rows: &[Registration], hide: bool) -> Result<Vec<&Registration>, String> {
    let mut changes = Vec::new();
    for row in rows.iter().filter(|r| r.hidden != hide) {
        if rows
            .iter()
            .any(|r| r.scope == row.scope && r.hidden == hide)
        {
            return Err("此入口与原有备份同时存在。为避免覆盖，已保留两者。".into());
        }
        changes.push(row);
    }
    Ok(changes)
}

fn apply(
    changes: &[&Registration],
    mut rename: impl FnMut(usize, &str, &str) -> Result<(), String>,
) -> Result<(), String> {
    let mut change = |i: usize, undo: bool| {
        let row = changes[i];
        let backup = format!("{BACKUP}{}", row.clsid);
        if row.hidden != undo {
            rename(i, &backup, &row.clsid)
        } else {
            rename(i, &row.clsid, &backup)
        }
    };
    for i in 0..changes.len() {
        if let Err(err) = change(i, false) {
            let mut message = err;
            for previous in (0..i).rev() {
                if let Err(undo_err) = change(previous, true) {
                    message.push_str(&format!(" 部分入口未能回滚，请刷新后检查。{undo_err}"));
                }
            }
            return Err(message);
        }
    }
    Ok(())
}

pub fn set_hidden(id: &str, hidden: bool) -> Result<(), String> {
    // Always rescan. Never use an argument from the UI or UAC helper as a path.
    let id = id.to_ascii_uppercase();
    let groups = inventory(Some(std::slice::from_ref(&id)))?;
    let rows = groups.get(&id).ok_or("未找到可管理的入口，请刷新列表。")?;
    let changes = changes(rows, hidden)?;
    // Open every affected view for writing before making the first change.
    let parents: Vec<_> = changes
        .iter()
        .map(|r| r.scope.open(KEY_WRITE).map_err(|err| r.scope.error(err)))
        .collect::<Result<_, _>>()?;
    apply(&changes, |i, old, new| {
        let scope = changes[i].scope;
        match parents[i].rename_subkey(old, new) {
            // On 32-bit Windows both WOW64 flags can refer to the same key.
            Err(err)
                if scope == Scope::Machine32
                    && err.kind() == io::ErrorKind::NotFound
                    && changes[..i].iter().any(|r| r.scope == Scope::Machine64)
                    && parents[i]
                        .open_subkey_with_flags(new, KEY_QUERY_VALUE | scope.view())
                        .is_ok() =>
            {
                Ok(())
            }
            result => result.map_err(|err| scope.error(err)),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registration(scope: Scope, hidden: bool) -> Registration {
        Registration {
            scope,
            clsid: BAIDU.to_lowercase(),
            name: known_id(BAIDU),
            hidden,
        }
    }

    #[test]
    fn a_registration_only_appears_when_the_shell_lists_it() {
        const CLOUD: &str = "{D5BE1ADA-C1D3-4DF9-9317-95D61C28F6FA}";
        const PHOTOS: &str = "{F0D63F85-37EC-4097-B30D-61B4A8917118}";
        let registrations = [BAIDU, THUNDER, CLOUD, PHOTOS].map(|id| {
            let row = Registration {
                scope: Scope::Machine64,
                clsid: id.into(),
                hidden: false,
                name: known_id(id),
            };
            summarize(id.to_owned(), &[row])
        });
        let guid = |id: &str| GUID::try_from(&id[1..37]).unwrap();
        let mut visible = HashSet::from([guid(BAIDU), guid(THUNDER), guid(PHOTOS)]);
        let entries = listed_entries(registrations.to_vec(), &visible);
        assert_eq!(
            entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            ["百度网盘", "迅雷下载", "iCloud 照片"]
        );
        assert!(entries.iter().all(|e| !e.hidden && !e.can_restore));
        visible.insert(guid(CLOUD));
        assert_eq!(listed_entries(registrations.to_vec(), &visible).len(), 4);
        assert!(listed_entries(registrations.to_vec(), &HashSet::new()).is_empty());
    }

    #[test]
    fn missing_items_are_only_recoverable_with_a_real_backup() {
        let rows = [
            registration(Scope::User, true),
            registration(Scope::Machine64, false),
        ];
        for slice in [&rows[..1], &rows[..]] {
            let entry = summarize(BAIDU.to_owned(), slice);
            let list = listed_entries(vec![entry], &HashSet::new());
            assert_eq!(list.len(), 1);
            assert!(list[0].hidden && list[0].can_restore);
        }
    }

    #[test]
    fn only_direct_non_system_clsid_keys_are_candidates() {
        for key in [
            "DelegateFolders",
            r"{679F137C-3162-45DA-BE3C-2F9C3D093F64}\child",
            "{679F137C-3162-45DA-BE3C-2F9C3D093F6G}",
            "OtherApp.Disabled.{679F137C-3162-45DA-BE3C-2F9C3D093F64}",
            "{088e3905-0323-4b02-9826-5d99428e115f}",
        ] {
            assert!(candidate(key, None).is_none());
        }
        let id = THUNDER.to_lowercase();
        let backup = format!("{BACKUP}{id}");
        assert_eq!(
            candidate(&backup, None),
            Some((id.as_str(), THUNDER.to_owned()))
        );
    }

    #[test]
    fn selected_ids_match_only_their_own_live_and_backup_keys() {
        let ids = [THUNDER.to_lowercase(), format!(r"{BAIDU}\child")];
        for key in [THUNDER.to_owned(), format!("{BACKUP}{THUNDER}")] {
            assert_eq!(
                candidate(&key, Some(&ids)),
                Some((THUNDER, THUNDER.to_owned()))
            );
        }
        assert!(candidate(BAIDU, Some(&ids)).is_none());
        assert!(candidate(&format!("{BACKUP}{BAIDU}"), Some(&ids)).is_none());
        assert!(candidate(SYSTEM_FOLDERS[1], Some(&[SYSTEM_FOLDERS[1].into()])).is_none());
        assert!(scan_selected(&[]).unwrap().is_empty());
    }

    #[test]
    fn matches_only_recognized_products_in_consistent_views() {
        assert_eq!(known_label(" Baidu Netdisk "), known_id(BAIDU));
        assert_eq!(known_label("迅雷下载"), known_id(THUNDER));
        assert_eq!(known_label("CLSID_ThisPCDownloadsRegFolder"), None);
        assert_eq!(known_label("我的迅雷下载文件"), None);
        let mut rows = [
            registration(Scope::User, false),
            registration(Scope::Machine64, false),
        ];
        assert_eq!(common_name(&rows), Some("百度网盘"));
        rows[1].name = None;
        assert_eq!(common_name(&rows), None);
        rows[1].name = known_id(THUNDER);
        assert_eq!(common_name(&rows), None);
    }

    #[test]
    fn partial_state_is_recoverable_without_touching_other_views() {
        let rows = [
            registration(Scope::User, true),
            registration(Scope::Machine64, false),
        ];
        let entry = summarize(BAIDU.to_owned(), &rows);
        assert!(!entry.hidden && entry.can_restore && entry.requires_admin);
        let restoring = changes(&rows, false).unwrap();
        assert_eq!(restoring.len(), 1);
        assert_eq!(restoring[0].scope, Scope::User);
        let hiding = changes(&rows, true).unwrap();
        assert_eq!(hiding.len(), 1);
        assert_eq!(hiding[0].scope, Scope::Machine64);
        assert!(changes(&rows[..1], true).unwrap().is_empty());
        assert!(changes(&rows[1..], false).unwrap().is_empty());
    }

    #[test]
    fn collisions_never_overwrite_a_reinstalled_app_or_its_backup() {
        let rows = [
            registration(Scope::Machine64, false),
            registration(Scope::Machine64, true),
        ];
        assert!(changes(&rows, true).is_err());
        assert!(changes(&rows, false).is_err());
    }

    #[test]
    fn hide_then_restore_preserves_the_original_key_name() {
        let mut key = BAIDU.to_lowercase();
        for hide in [true, false] {
            let rows = [registration(Scope::User, !hide)];
            apply(&changes(&rows, hide).unwrap(), |_, old, new| {
                assert_eq!(key, old);
                key = new.to_owned();
                Ok(())
            })
            .unwrap();
            assert_eq!(key.starts_with(BACKUP), hide);
        }
        assert_eq!(key, BAIDU.to_lowercase());
    }

    #[test]
    fn failed_write_rolls_back_previous_views_in_reverse_order() {
        let rows = [
            registration(Scope::User, false),
            registration(Scope::Machine64, false),
            registration(Scope::Machine32, false),
        ];
        let mut log = Vec::new();
        let result = apply(&changes(&rows, true).unwrap(), |idx, old, new| {
            assert_ne!(old.starts_with(BACKUP), new.starts_with(BACKUP));
            log.push((idx, new.starts_with(BACKUP)));
            if idx == 2 {
                Err("拒绝访问".into())
            } else {
                Ok(())
            }
        });
        assert_eq!(result, Err("拒绝访问".into()));
        assert_eq!(
            log,
            [(0, true), (1, true), (2, true), (1, false), (0, false)]
        );
    }
}
