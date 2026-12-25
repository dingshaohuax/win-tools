//! Manage Explorer's shortcut overlay. Never touch IsShortcut or the .lnk association.
use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use winreg::enums::*;
use winreg::transaction::Transaction;
use winreg::types::ToRegValue;
use winreg::{RegKey, RegValue};

const SHELL_ICONS: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\Shell Icons";
const OVERLAY: &str = "29";
const SETTINGS: &str = r"SOFTWARE\WinTools";
const BACKUP: &str = "ShortcutArrow29.v1";
const READ: u32 = KEY_QUERY_VALUE | KEY_WOW64_64KEY;
const WRITE: u32 = READ | KEY_SET_VALUE;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArrowState {
    Default,
    Hidden,
    /// An earlier icon that can render black, or a missing cache file.
    LegacyHidden,
    Custom,
}

struct Overlay {
    current: RegValue,
    legacy: RegValue,
    available: bool,
}

impl Overlay {
    fn new(path: &Path) -> Self {
        Self {
            current: path.as_os_str().to_reg_value(),
            legacy: path
                .with_file_name("blank-arrow-v1.ico")
                .as_os_str()
                .to_reg_value(),
            available: path.is_file(),
        }
    }

    fn state(&self, value: &RegValue) -> ArrowState {
        if value == &self.current && self.available {
            ArrowState::Hidden
        } else if value == &self.legacy || value == &self.current {
            ArrowState::LegacyHidden
        } else {
            ArrowState::Custom
        }
    }

    fn valid_original(&self, value: &RegValue) -> bool {
        matches!(value.vtype, REG_SZ | REG_EXPAND_SZ)
            && value.bytes != self.current.bytes
            && value.bytes != self.legacy.bytes
    }
}

pub fn status() -> Result<ArrowState, String> {
    let machine = RegKey::predef(HKEY_LOCAL_MACHINE);
    let current = machine
        .open_subkey_with_flags(SHELL_ICONS, READ)
        .and_then(|key| key.get_raw_value(OVERLAY));
    match optional(current).map_err(|err| format!("读取快捷方式设置失败，{err}"))? {
        None => Ok(ArrowState::Default),
        Some(value) => {
            let path = icon_path().map_err(|err| format!("读取图标路径失败，{err}"))?;
            Ok(Overlay::new(&path).state(&value))
        }
    }
}

/// Both creating the backup and removing it update this private key's timestamp.
/// This also works with settings written by v0.1.0, including after a restore.
pub(crate) fn last_change() -> Option<u64> {
    let key = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(SETTINGS, READ)
        .ok()?;
    let time = key.query_info().ok()?.last_write_time;
    Some((u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime))
}

pub fn hide() -> Result<(), String> {
    update(true).map_err(describe_error)
}

pub fn restore() -> Result<(), String> {
    update(false).map_err(describe_error)
}

fn describe_error(err: io::Error) -> String {
    if err.kind() == ErrorKind::PermissionDenied {
        format!("需要管理员权限才能修改所有用户的快捷方式箭头。{err}")
    } else {
        format!("无法修改快捷方式箭头。{err}")
    }
}

fn optional<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        other => other.map(Some),
    }
}

enum Edit {
    Keep,
    Hide(RegValue),
    Restore(Option<RegValue>),
}

fn plan(
    hide: bool,
    current: Option<RegValue>,
    saved: Option<RegValue>,
    overlay: &Overlay,
) -> io::Result<Edit> {
    let state = current
        .as_ref()
        .map_or(ArrowState::Default, |v| overlay.state(v));
    let hidden = matches!(state, ArrowState::Hidden | ArrowState::LegacyHidden);
    if let Some(saved) = saved {
        // Keep REG_SZ and REG_EXPAND_SZ byte-for-byte, including any trailing NULs.
        // A zero-length REG_NONE records that Explorer previously used its default.
        let was_default = saved.vtype == REG_NONE && saved.bytes.is_empty();
        let was_custom = overlay.valid_original(&saved);
        if !was_default && !was_custom {
            return Err(io::Error::other("箭头备份异常，已保留当前设置。"));
        }
        if !hidden && current.as_ref() != was_custom.then_some(&saved) {
            return Err(io::Error::other(
                "检测到其他程序修改了箭头，已保留当前设置和原备份。",
            ));
        }
        if !hide {
            return Ok(Edit::Restore(was_custom.then_some(saved)));
        }
        if state == ArrowState::Hidden {
            return Ok(Edit::Keep);
        }
        // Reapply the original bytes on repair, never back up our own overlay.
        return Ok(Edit::Hide(saved));
    } else if hidden {
        return Err(io::Error::other("找不到原箭头备份，已保留当前设置。"));
    } else if !hide {
        return Ok(Edit::Keep);
    }

    let original = match current {
        None => RegValue {
            vtype: REG_NONE,
            bytes: Vec::new(),
        },
        Some(value) if overlay.valid_original(&value) => value,
        Some(_) => return Err(io::Error::other("箭头设置的类型异常，未覆盖原值。")),
    };
    Ok(Edit::Hide(original))
}

fn update(hide: bool) -> io::Result<()> {
    let path = icon_path()?;
    let overlay = Overlay::new(&path);
    let machine = RegKey::predef(HKEY_LOCAL_MACHINE);
    // Both registry writes commit together. An error drops the transaction unchanged.
    let tx = Transaction::new()?;
    let (icons, _) = machine.create_subkey_transacted_with_flags(SHELL_ICONS, &tx, WRITE)?;
    let (settings, _) = machine.create_subkey_transacted_with_flags(SETTINGS, &tx, WRITE)?;
    let current = optional(icons.get_raw_value(OVERLAY))?;
    let saved = optional(settings.get_raw_value(BACKUP))?;
    match plan(hide, current, saved, &overlay)? {
        Edit::Keep => return if hide { ensure_icon(&path) } else { Ok(()) },
        Edit::Hide(original) => {
            settings.set_raw_value(BACKUP, &original)?;
            icons.set_raw_value(OVERLAY, &overlay.current)?;
            ensure_icon(&path)?;
        }
        Edit::Restore(original) => {
            match original {
                Some(value) => icons.set_raw_value(OVERLAY, &value)?,
                None => {
                    optional(icons.delete_value(OVERLAY))?;
                }
            }
            settings.delete_value(BACKUP)?;
        }
    }
    tx.commit()
}

fn icon_path() -> io::Result<PathBuf> {
    // This machine-wide setting must not be sourced from a caller's environment.
    let key = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(r"SOFTWARE\Microsoft\Windows\CurrentVersion", READ)?;
    let root: String = key.get_value("ProgramFilesDir")?;
    let directory = Path::new(&root);
    if !directory.is_absolute() || root.starts_with('\\') || root.contains(',') {
        return Err(io::Error::other("程序文件目录不适合存放系统图标。"));
    }
    Ok(directory.join(r"WinTools Cache\blank-arrow-v2.ico"))
}

fn ensure_icon(path: &Path) -> io::Result<()> {
    const REPARSE_POINT: u32 = 0x400;
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("图标路径无效。"))?;
    if let Err(err) = fs::create_dir(dir)
        && err.kind() != ErrorKind::AlreadyExists
    {
        return Err(err);
    }
    let metadata = fs::symlink_metadata(dir)?;
    if !metadata.is_dir() || metadata.file_attributes() & REPARSE_POINT != 0 {
        return Err(io::Error::other("图标缓存目录异常。"));
    }
    let icon = transparent_ico();
    // Keep the cache across restores, as Explorer may still hold the old path.
    match File::create_new(path) {
        Ok(mut file) => {
            let result = file.write_all(&icon).and_then(|_| file.sync_all());
            if result.is_err() {
                drop(file);
                let _ = fs::remove_file(path);
            }
            result
        }
        Err(err) if err.kind() == ErrorKind::AlreadyExists => {
            let metadata = fs::symlink_metadata(path)?;
            if metadata.is_file()
                && metadata.file_attributes() & REPARSE_POINT == 0
                && metadata.len() == icon.len() as u64
                && fs::read(path)? == icon
            {
                return Ok(());
            }
            Err(io::Error::other(format!(
                "已有同名文件，未覆盖 {}。",
                path.display()
            )))
        }
        Err(err) => Err(err),
    }
}

fn transparent_ico() -> Vec<u8> {
    const SIZES: [u32; 6] = [16, 24, 32, 48, 64, 128];
    let mut ico = vec![0, 0, 1, 0, SIZES.len() as u8, 0];
    ico.resize(6 + 16 * SIZES.len(), 0);
    for (i, size) in SIZES.into_iter().enumerate() {
        let offset = ico.len() as u32;
        let rgba = 4 * size * size;
        let mask = 4 * size.div_ceil(32) * size;
        let entry = &mut ico[6 + i * 16..][..16];
        entry[..8].copy_from_slice(&[size as u8, size as u8, 0, 0, 1, 0, 32, 0]);
        entry[8..12].copy_from_slice(&(40 + rgba + mask).to_le_bytes());
        entry[12..].copy_from_slice(&offset.to_le_bytes());
        // BITMAPINFOHEADER height includes the color bitmap and the 1-bit AND mask.
        ico.extend_from_slice(&40_u32.to_le_bytes());
        ico.extend_from_slice(&size.to_le_bytes());
        ico.extend_from_slice(&(size * 2).to_le_bytes());
        ico.extend_from_slice(&[1, 0, 32, 0]);
        ico.resize((offset + 40 + rgba) as usize, 0);
        // The Shell treats entirely zero alpha as a legacy bitmap. Resampling
        // can discard its mask and produce an opaque black square. A single
        // pixel vanishes at 125% scale; a 2x2 patch at 1/255 survives.
        for y in 0..2 {
            for x in 0..2 {
                ico[(offset + 40 + (y * size + x) * 4 + 3) as usize] = 1;
            }
        }
        ico.resize((offset + 40 + rgba + mask) as usize, 0xff);
    }
    ico
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blank() -> RegValue {
        "blank.ico".to_reg_value()
    }

    fn overlay() -> Overlay {
        Overlay {
            current: blank(),
            legacy: "legacy.ico".to_reg_value(),
            available: true,
        }
    }

    fn custom() -> RegValue {
        let mut value = r"%ProgramFiles%\示例\箭头.ico".to_reg_value();
        value.vtype = REG_EXPAND_SZ;
        value
    }

    #[test]
    fn hiding_then_restoring_preserves_the_exact_original_value() {
        for (original, expected) in [
            (None, None),
            (Some(custom()), Some(custom())),
            (Some("".to_reg_value()), Some("".to_reg_value())),
        ] {
            let Edit::Hide(saved) = plan(true, original, None, &overlay()).unwrap() else {
                panic!("expected a backup");
            };
            let Edit::Restore(restored) =
                plan(false, Some(blank()), Some(saved), &overlay()).unwrap()
            else {
                panic!("expected restore");
            };
            assert_eq!(restored, expected);
        }
    }

    #[test]
    fn repeating_an_operation_is_a_noop() {
        assert!(matches!(
            plan(true, Some(blank()), Some(custom()), &overlay()),
            Ok(Edit::Keep)
        ));
        assert!(matches!(
            plan(false, Some(custom()), None, &overlay()),
            Ok(Edit::Keep)
        ));
        assert!(matches!(
            plan(false, None, None, &overlay()),
            Ok(Edit::Keep)
        ));
    }

    #[test]
    fn conflicting_edits_and_invalid_or_missing_backups_are_rejected() {
        for hide in [true, false] {
            assert!(
                plan(
                    hide,
                    Some("changed".to_reg_value()),
                    Some(custom()),
                    &overlay()
                )
                .is_err()
            );
            assert!(plan(hide, Some(blank()), Some(7u32.to_reg_value()), &overlay()).is_err());
            assert!(plan(hide, Some(blank()), None, &overlay()).is_err());
            assert!(plan(hide, Some(overlay().legacy), None, &overlay()).is_err());
            assert!(plan(hide, Some(overlay().legacy), Some(blank()), &overlay()).is_err());
            assert!(plan(hide, Some(blank()), Some(overlay().legacy), &overlay()).is_err());
        }
        assert!(plan(true, Some(7u32.to_reg_value()), None, &overlay()).is_err());
    }

    // Use the Shell's extractor here: LoadImageW alone also succeeds on v1.
    fn assert_transparent(name: &[u16], size: i32) {
        use std::ptr::null_mut;
        use windows_sys::Win32::{
            Graphics::Gdi::*,
            UI::{Shell::SHDefExtractIconW, WindowsAndMessaging::*},
        };
        assert_eq!(name.last(), Some(&0));
        // SAFETY: the filename is terminated and the DIB contains exactly
        // size*size 32-bit pixels. Flush GDI before reading its memory.
        unsafe {
            let mut icon = null_mut();
            assert_eq!(
                SHDefExtractIconW(name.as_ptr(), 0, 0, &mut icon, null_mut(), size as u32),
                0
            );
            assert!(!icon.is_null());
            let dc = CreateCompatibleDC(null_mut());
            assert!(!dc.is_null());
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: size,
                    biHeight: -size,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = null_mut();
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            assert!(!bitmap.is_null() && !bits.is_null());
            let old = SelectObject(dc, bitmap);
            assert!(!old.is_null());
            let count = (size * size) as usize;
            std::slice::from_raw_parts_mut(bits.cast::<u32>(), count).fill(0xffffffff);
            let drawn = DrawIconEx(dc, 0, 0, icon, size, size, 0, null_mut(), DI_NORMAL);
            GdiFlush();
            let transparent = std::slice::from_raw_parts(bits.cast::<u32>(), count)
                .iter()
                .all(|pixel| pixel & 0xfefefe == 0xfefefe);
            SelectObject(dc, old);
            DeleteObject(bitmap);
            DeleteDC(dc);
            DestroyIcon(icon);
            assert_ne!(drawn, 0);
            assert!(transparent, "unexpected visible overlay at {size} px");
        }
    }

    #[test]
    fn shell_renders_the_icon_transparently_and_foreign_files_are_preserved() {
        use std::os::windows::ffi::OsStrExt;

        let dir = std::env::temp_dir().join(format!("win-tools-icon-test-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let file = dir.join("test.ico");
        ensure_icon(&file).unwrap();
        ensure_icon(&file).unwrap();
        let name: Vec<_> = file.as_os_str().encode_wide().chain([0]).collect();
        for size in 12..=256 {
            assert_transparent(&name, size);
        }
        fs::write(&file, b"existing").unwrap();
        assert!(ensure_icon(&file).is_err());
        assert_eq!(fs::read(&file).unwrap(), b"existing");
        fs::remove_file(&file).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
