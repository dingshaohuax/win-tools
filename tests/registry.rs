//! Exercise the actual Win32 APIs in a private process. The only real registry
//! location created by this test is a new, randomly named child of HKCU\Software.
#![cfg(windows)]

use win_tools::{
    actions::{self, Outcome, Request, Target},
    arrows, namespace, startup,
};

use std::{
    env, fs, io::ErrorKind, os::windows::fs::MetadataExt, path::Path, process::Command,
    ptr::null_mut,
};
use windows_sys::Win32::System::{Com::CoCreateGuid, Registry::RegOverridePredefKey};
use windows_sys::core::GUID;
use winreg::{HKEY, RegKey, enums::*, transaction::Transaction, types::ToRegValue};

const VERSION: &str = r"Software\Microsoft\Windows\CurrentVersion";
const NAMESPACE: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\MyComputer\NameSpace";
const ICONS: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Shell Icons";
const SETTINGS: &str = r"Software\WinTools";
const BACKUP: &str = "ShortcutArrow29.v1";
const ICON: &str = r"WinTools Cache\blank-arrow-v2.ico";
const FOLDER_APP: &str = "测试 启动项.exe";

struct Mapping(HKEY);

impl Mapping {
    fn install(hive: HKEY, key: &RegKey) -> Self {
        // SAFETY: hive is a predefined handle and key is a live private subkey.
        assert_eq!(unsafe { RegOverridePredefKey(hive, key.raw_handle()) }, 0);
        Self(hive)
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: a null replacement removes this process's override.
        let status = unsafe { RegOverridePredefKey(self.0, null_mut()) };
        if !std::thread::panicking() {
            assert_eq!(status, 0);
        }
    }
}

#[test]
fn isolated_registry_round_trip() {
    // Ensure that only this test can be running when redirecting predefined hives.
    const CHILD: &str = "WIN_TOOLS_REGISTRY_TEST_CHILD";
    if env::var_os(CHILD).is_none() {
        let result = Command::new(env::current_exe().unwrap())
            .args(["--exact", "isolated_registry_round_trip", "--nocapture"])
            .env(CHILD, "1")
            .status()
            .unwrap();
        assert!(result.success());
        return;
    }

    let mut guid = GUID::from_u128(0);
    // SAFETY: guid is writable and correctly aligned.
    assert_eq!(unsafe { CoCreateGuid(&mut guid) }, 0);
    let name = format!(
        "WinTools-Test-{:08x}{:04x}{:04x}{:016x}",
        guid.data1,
        guid.data2,
        guid.data3,
        u64::from_be_bytes(guid.data4)
    );
    let dir = env::temp_dir().join(&name);
    // Hold the original parent handle throughout so cleanup cannot be redirected.
    let parent = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags("Software", KEY_ALL_ACCESS)
        .unwrap();
    let (root, disposition) = parent.create_subkey(&name).unwrap();
    assert_eq!(
        disposition, REG_CREATED_NEW_KEY,
        "refusing to use an existing key"
    );
    let mut dir_created = false;
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        fs::create_dir(&dir).unwrap();
        dir_created = true;
        let user = root.create_subkey("User").unwrap().0;
        let machine = root.create_subkey("Machine").unwrap().0;
        for (key, label) in [(&user, "user"), (&machine, "machine")] {
            let version = key.create_subkey(VERSION).unwrap().0;
            version.set_value(&name, &label).unwrap();
            version
                .set_value("ProgramFilesDir", &dir.as_os_str())
                .unwrap();
        }
        let _hkcu = Mapping::install(HKEY_CURRENT_USER, &user);
        let _hklm = Mapping::install(HKEY_LOCAL_MACHINE, &machine);
        verify_mappings(&name, &dir);
        check_file_display(&user);
        check_arrows(&machine, &dir);
        check_namespace(&user, &machine);
        check_startup(&user, &machine, &dir);
    }));
    drop(root);
    let deleted = parent.delete_subkey_all(&name);
    if dir_created {
        // Clean up only known fixtures, never delete a directory recursively.
        let icon = dir.join(ICON);
        let check_dir = |path: &Path| {
            let info = fs::symlink_metadata(path).unwrap();
            assert!(info.is_dir() && info.file_attributes() & 0x400 == 0);
        };
        check_dir(&dir);
        let app = dir.join(FOLDER_APP);
        if app.exists() {
            fs::remove_file(app).unwrap();
        }
        if let Some(cache) = icon.parent().filter(|path| path.exists()) {
            check_dir(cache);
            if icon.exists() {
                fs::remove_file(&icon).unwrap();
            }
            fs::remove_dir(cache).unwrap();
        }
        fs::remove_dir(&dir).unwrap();
        assert!(!dir.try_exists().unwrap());
    }
    deleted.unwrap();
    assert_eq!(
        parent.open_subkey(&name).unwrap_err().kind(),
        ErrorKind::NotFound
    );
    if let Err(reason) = result {
        std::panic::resume_unwind(reason);
    }
}

fn check_file_display(user: &RegKey) {
    use win_tools::files::{Setting, read, set};

    let path = format!(r"{VERSION}\Explorer\Advanced");
    let machine = RegKey::predef(HKEY_LOCAL_MACHINE);
    let state = || {
        let settings = read().unwrap();
        (settings.show_hidden, settings.show_extensions)
    };
    assert_eq!(state(), (false, false));
    assert_eq!(
        user.open_subkey(&path).unwrap_err().kind(),
        ErrorKind::NotFound
    );

    set(Setting::Hidden, true).unwrap();
    let key = user
        .open_subkey_with_flags(&path, KEY_READ | KEY_SET_VALUE)
        .unwrap();
    assert_eq!(state(), (true, false));
    assert_eq!(key.get_raw_value("Hidden").unwrap(), 1u32.to_reg_value());
    for name in ["HideFileExt", "ShowSuperHidden"] {
        assert_eq!(
            key.get_raw_value(name).unwrap_err().kind(),
            ErrorKind::NotFound
        );
    }

    key.set_value("Unrelated", &"keep").unwrap();
    for (setting, show, hidden, hide_ext, protected) in [
        (Setting::Extensions, true, 1u32, 0u32, 1u32),
        (Setting::Hidden, false, 2, 0, 1),
        (Setting::Extensions, false, 2, 1, 0),
        (Setting::Hidden, true, 1, 1, 0),
    ] {
        key.set_value("ShowSuperHidden", &protected).unwrap();
        set(setting, show).unwrap();
        assert_eq!(state(), (hidden == 1, hide_ext == 0));
        for (name, value) in [
            ("Hidden", hidden),
            ("HideFileExt", hide_ext),
            ("ShowSuperHidden", protected),
        ] {
            assert_eq!(key.get_raw_value(name).unwrap(), value.to_reg_value());
        }
        assert_eq!(
            key.get_raw_value("Unrelated").unwrap(),
            "keep".to_reg_value()
        );
    }

    for (setting, name) in [
        (Setting::Hidden, "Hidden"),
        (Setting::Extensions, "HideFileExt"),
    ] {
        let before = key.get_raw_value(name).unwrap();
        key.set_value(name, &"unexpected type").unwrap();
        assert!(set(setting, true).is_err());
        assert_eq!(
            key.get_raw_value(name).unwrap(),
            "unexpected type".to_reg_value()
        );
        key.set_raw_value(name, &before).unwrap();
    }
    assert_eq!(
        machine.open_subkey(&path).unwrap_err().kind(),
        ErrorKind::NotFound
    );
}

fn check_startup(user: &RegKey, machine: &RegKey, dir: &Path) {
    use startup::Source::*;
    const NAME: &str = "测试 启动项";
    let run = format!(r"{VERSION}\Run");
    let approved = format!(r"{VERSION}\Explorer\StartupApproved");
    let user_run = user.create_subkey(&run).unwrap().0;
    let machine_run = machine.create_subkey(&run).unwrap().0;
    let path = env::current_exe().unwrap();
    let command = format!(r#""{}" --background"#, path.display());
    // Redirect the common Startup folder only inside the private machine hive.
    // Its executable is copied into a temp directory and is never launched.
    fs::copy(&path, dir.join(FOLDER_APP)).unwrap();
    machine
        .create_subkey(format!(r"{VERSION}\Explorer\User Shell Folders"))
        .unwrap()
        .0
        .set_value("Common Startup", &dir.as_os_str())
        .unwrap();
    for key in [&user_run, &machine_run] {
        key.set_value(NAME, &command).unwrap();
    }
    user_run
        .set_value("失效", &r"C:\WinTools-NoSuchDirectory\missing.exe")
        .unwrap();
    user_run
        .set_value("系统", &r"%SystemRoot%\System32\cmd.exe")
        .unwrap();
    let scan = || startup::scan().unwrap();
    let before = scan();
    assert!(
        before
            .iter()
            .any(|e| e.source == CommonFolder && e.key_name == FOLDER_APP)
    );
    assert!(
        !before
            .iter()
            .any(|e| matches!(e.key_name.as_str(), "失效" | "系统"))
    );
    let change = |entry: &startup::Entry, hide| {
        let req = Request {
            target: Target::Startup(entry.id.clone()),
            hide,
        };
        actions::execute(&req, false, 0)
    };
    for (source, root, subkey) in [
        (UserRun, user, "Run"),
        (MachineRun, machine, "Run"),
        // Both views map to the same test hive, but use distinct approval keys.
        (MachineRun32, machine, "Run32"),
    ] {
        let item = before
            .iter()
            .find(|e| e.source == source && e.key_name == NAME)
            .unwrap();
        assert_eq!(item.enabled, Some(true));
        assert!(matches!(change(item, true), Ok(Outcome::Completed)));
        let key = root.open_subkey(format!(r"{approved}\{subkey}")).unwrap();
        let off = key.get_raw_value(NAME).unwrap();
        assert_eq!(off.vtype, REG_BINARY);
        assert_eq!(off.bytes.len(), 12);
        assert_eq!(off.bytes[0], 3);
        assert!(change(item, true).is_err());
        assert_eq!(key.get_raw_value(NAME).unwrap(), off);
        for e in scan().iter().filter(|e| e.key_name == NAME) {
            assert_eq!(e.enabled, Some(e.source != source));
        }
        assert!(matches!(change(item, false), Ok(Outcome::Completed)));
        assert_eq!(
            key.get_raw_value(NAME).unwrap().bytes,
            [2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        );
        for key in [&user_run, &machine_run] {
            assert_eq!(key.get_raw_value(NAME).unwrap(), command.to_reg_value());
        }
    }
    let item = before
        .iter()
        .find(|e| e.source == UserRun && e.key_name == NAME)
        .unwrap();
    let key = user.create_subkey(format!(r"{approved}\Run")).unwrap().0;
    user_run
        .set_value(NAME, &format!("{command} --changed"))
        .unwrap();
    assert!(change(item, true).is_err());
    assert_eq!(key.get_raw_value(NAME).unwrap().bytes[0], 2);
    user_run.set_value(NAME, &command).unwrap();
    key.set_value(NAME, &42u32).unwrap();
    assert!(change(item, true).is_err());
    assert_eq!(key.get_value::<u32, _>(NAME).unwrap(), 42);
    user_run.delete_value(NAME).unwrap();
    assert!(!scan().iter().any(|e| e.id == item.id));

    // The command and its opaque ID stay identical when the file changes.
    // A single-item request must still recheck that target before writing.
    let app = dir.join(FOLDER_APP);
    let candidate = format!(
        r#""{}" --autostart"#,
        app.display().to_string().replace('\\', "/")
    );
    user_run.set_value("临时程序", &candidate).unwrap();
    let selected = scan()
        .into_iter()
        .find(|e| e.source == UserRun && e.key_name == "临时程序")
        .unwrap();
    assert_eq!(selected.path, app);
    assert!(matches!(change(&selected, true), Ok(Outcome::Completed)));
    fs::write(&app, b"not an executable").unwrap();
    assert!(change(&selected, false).is_err());
    fs::remove_file(&app).unwrap();
    assert!(change(&selected, false).is_err());
    assert_eq!(key.get_raw_value("临时程序").unwrap().bytes[0], 3);
    fs::copy(&path, &app).unwrap();
    user_run.delete_value("临时程序").unwrap();

    // Three identically named registrations have independent approval values.
    user_run.set_value(NAME, &command).unwrap();
    key.delete_value(NAME).unwrap();
    let run32 = machine
        .create_subkey(format!(r"{approved}\Run32"))
        .unwrap()
        .0;
    let mut enabled = run32.get_raw_value(NAME).unwrap();
    enabled.bytes[0] = 6;
    run32.set_raw_value(NAME, &enabled).unwrap();
    for label in ["已禁用", "只读"] {
        user_run.set_value(label, &command).unwrap();
    }
    let mut disabled = run32.get_raw_value(NAME).unwrap();
    disabled.bytes[0] = 7;
    key.set_raw_value("已禁用", &disabled).unwrap();
    key.set_value("只读", &42u32).unwrap();
    let fresh = scan();
    let mut ids: Vec<_> = fresh
        .iter()
        .filter(|e| e.enabled == Some(true))
        .map(|e| e.id.clone())
        .collect();
    ids.reverse(); // The visible order is irrelevant to batch selection.
    assert_eq!(
        fresh
            .iter()
            .filter(|e| e.key_name == NAME && e.enabled == Some(true))
            .count(),
        3
    );
    let batch = |ids: &[String], hide| {
        // Never elevate this process. Both machine and user writes are isolated.
        actions::execute(
            &Request {
                target: Target::DisableAllStartup(ids.to_vec()),
                hide,
            },
            false,
            0,
        )
    };
    assert!(batch(&ids, false).is_err());
    assert!(batch(&ids[1..], true).is_err());
    for invalid in [
        ids[0].clone(),
        "10000000000000000".into(),
        fresh
            .iter()
            .find(|e| e.key_name == "只读")
            .unwrap()
            .id
            .clone(),
        fresh
            .iter()
            .find(|e| e.key_name == "已禁用")
            .unwrap()
            .id
            .clone(),
    ] {
        let mut stale = ids.clone();
        stale[1] = invalid;
        assert!(batch(&stale, true).is_err());
    }
    user_run
        .set_value(NAME, &format!("{command} --changed"))
        .unwrap();
    assert!(batch(&ids, true).is_err());
    user_run.set_value(NAME, &command).unwrap();

    // Hold a competing uncommitted update on the last Run view. The normal
    // discovery pass still sees an enabled item, but staging its write fails.
    let blocker = Transaction::new().unwrap();
    let locked = machine
        .open_subkey_transacted_with_flags(format!(r"{approved}\Run32"), &blocker, KEY_SET_VALUE)
        .unwrap();
    locked.set_raw_value(NAME, &disabled).unwrap();
    assert!(
        scan()
            .iter()
            .any(|e| e.source == MachineRun32 && e.key_name == NAME && e.enabled == Some(true))
    );
    assert!(batch(&ids, true).is_err());
    drop(locked);
    blocker.rollback().unwrap();
    assert_eq!(
        key.get_raw_value(NAME).unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert_eq!(run32.get_raw_value(NAME).unwrap(), enabled);
    assert!(
        scan()
            .iter()
            .filter(|e| ids.contains(&e.id))
            .all(|e| e.enabled == Some(true))
    );

    assert!(matches!(batch(&ids, true), Ok(Outcome::Completed)));
    assert_eq!(
        scan()
            .iter()
            .filter(|e| ids.contains(&e.id) && e.enabled == Some(false))
            .count(),
        ids.len()
    );
    assert_eq!(key.get_raw_value(NAME).unwrap().bytes[0], 3);
    assert_eq!(run32.get_raw_value(NAME).unwrap().bytes[0], 7);
    let folder = machine
        .open_subkey(format!(r"{approved}\StartupFolder"))
        .unwrap();
    assert_eq!(folder.get_raw_value(FOLDER_APP).unwrap().bytes[0], 3);
    assert!(dir.join(FOLDER_APP).is_file());
    assert_eq!(key.get_raw_value("已禁用").unwrap(), disabled);
    assert_eq!(key.get_value::<u32, _>("只读").unwrap(), 42);
    for run in [&user_run, &machine_run] {
        assert_eq!(run.get_raw_value(NAME).unwrap(), command.to_reg_value());
    }
    assert!(batch(&ids, true).is_err());
}

fn verify_mappings(marker: &str, dir: &Path) {
    // Fail closed: only reads through predefined hives until both views and
    // transacted reads find our per-run marker and the exact private directory.
    for (hive, label) in [(HKEY_CURRENT_USER, "user"), (HKEY_LOCAL_MACHINE, "machine")] {
        for view in [0, KEY_WOW64_32KEY, KEY_WOW64_64KEY] {
            let mapped = RegKey::predef(hive);
            let probe = |key: RegKey| {
                assert_eq!(key.get_value::<String, _>(marker).unwrap(), label);
                assert_eq!(
                    key.get_raw_value("ProgramFilesDir").unwrap(),
                    dir.as_os_str().to_reg_value()
                );
            };
            probe(
                mapped
                    .open_subkey_with_flags(VERSION, KEY_QUERY_VALUE | view)
                    .unwrap(),
            );
            let tx = Transaction::new().unwrap();
            probe(
                mapped
                    .open_subkey_transacted_with_flags(VERSION, &tx, KEY_QUERY_VALUE | view)
                    .unwrap(),
            );
            let (existing, disposition) = mapped
                .create_subkey_transacted_with_flags(VERSION, &tx, KEY_QUERY_VALUE | view)
                .unwrap();
            assert_eq!(disposition, REG_OPENED_EXISTING_KEY);
            probe(existing);
            tx.rollback().unwrap();
        }
    }
}

fn check_arrows(machine: &RegKey, dir: &Path) {
    use arrows::ArrowState::*;
    let file = dir.join(ICON);
    assert_eq!(arrows::status().unwrap(), Default);
    // File collision after staging both registry writes must roll them both back.
    fs::create_dir(file.parent().unwrap()).unwrap();
    fs::write(&file, b"foreign").unwrap();
    assert!(arrows::hide().is_err());
    assert_eq!(fs::read(&file).unwrap(), b"foreign");
    for key in [ICONS, SETTINGS] {
        assert_eq!(
            machine.open_subkey(key).unwrap_err().kind(),
            ErrorKind::NotFound
        );
    }
    fs::remove_file(&file).unwrap();

    arrows::hide().unwrap();
    arrows::hide().unwrap();
    assert_eq!(arrows::status().unwrap(), Hidden);
    let icons = machine
        .open_subkey_with_flags(ICONS, KEY_READ | KEY_SET_VALUE)
        .unwrap();
    let settings = machine
        .open_subkey_with_flags(SETTINGS, KEY_READ | KEY_SET_VALUE)
        .unwrap();
    let overlay = icons.get_raw_value("29").unwrap();
    assert_eq!(overlay, file.as_os_str().to_reg_value());
    assert!(file.is_file());
    assert_eq!(settings.get_raw_value(BACKUP).unwrap().vtype, REG_NONE);
    fs::remove_file(&file).unwrap();
    assert_eq!(arrows::status().unwrap(), LegacyHidden);
    arrows::hide().unwrap();
    assert_eq!(arrows::status().unwrap(), Hidden);
    assert!(file.is_file());
    assert_eq!(settings.get_raw_value(BACKUP).unwrap().vtype, REG_NONE);
    arrows::restore().unwrap();
    arrows::restore().unwrap();
    assert_eq!(
        icons.get_raw_value("29").unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert_eq!(
        settings.get_raw_value(BACKUP).unwrap_err().kind(),
        ErrorKind::NotFound
    );

    let mut original = r"%ProgramFiles%\原箭头.ico".to_reg_value();
    original.vtype = REG_EXPAND_SZ;
    let legacy = file
        .with_file_name("blank-arrow-v1.ico")
        .as_os_str()
        .to_reg_value();
    icons.set_raw_value("29", &legacy).unwrap();
    assert_eq!(arrows::status().unwrap(), LegacyHidden);
    assert!(arrows::hide().is_err());
    assert!(arrows::restore().is_err());
    settings.set_raw_value(BACKUP, &overlay).unwrap();
    assert!(arrows::hide().is_err());
    assert!(arrows::restore().is_err());
    assert_eq!(icons.get_raw_value("29").unwrap(), legacy);
    assert_eq!(settings.get_raw_value(BACKUP).unwrap(), overlay);
    for migrate in [false, true] {
        icons.set_raw_value("29", &legacy).unwrap();
        settings.set_raw_value(BACKUP, &original).unwrap();
        if migrate {
            arrows::hide().unwrap();
            assert_eq!(arrows::status().unwrap(), Hidden);
            assert_eq!(icons.get_raw_value("29").unwrap(), overlay);
            assert_eq!(settings.get_raw_value(BACKUP).unwrap(), original);
        }
        arrows::restore().unwrap();
        assert_eq!(icons.get_raw_value("29").unwrap(), original);
        assert_eq!(
            settings.get_raw_value(BACKUP).unwrap_err().kind(),
            ErrorKind::NotFound
        );
    }
    icons.set_raw_value("29", &original).unwrap();
    assert_eq!(arrows::status().unwrap(), Custom);
    arrows::hide().unwrap();
    icons.set_value("29", &"external.ico").unwrap();
    assert!(arrows::restore().is_err());
    assert_eq!(
        icons.get_raw_value("29").unwrap(),
        "external.ico".to_reg_value()
    );
    assert_eq!(settings.get_raw_value(BACKUP).unwrap(), original);
    icons.set_raw_value("29", &overlay).unwrap();
    arrows::restore().unwrap();
    assert_eq!(icons.get_raw_value("29").unwrap(), original);
    assert_eq!(
        settings.get_raw_value(BACKUP).unwrap_err().kind(),
        ErrorKind::NotFound
    );
}

fn check_namespace(user: &RegKey, machine: &RegKey) {
    const BAIDU: &str = "{679F137C-3162-45DA-BE3C-2F9C3D093F64}";
    const THUNDER: &str = "{67486EAA-ED7F-4F84-82EB-26F23F57D690}";
    const DOWNLOADS: &str = "{374DE290-123F-4565-9164-39C4925E467B}";
    const UNKNOWN: &str = "{AD1085C4-E350-4266-AF7F-C5638A4F247C}";
    let user = user.create_subkey(NAMESPACE).unwrap().0;
    let machine = machine.create_subkey(NAMESPACE).unwrap().0;
    let seed = |parent: &RegKey, id: &str, text: &str| {
        let key = parent.create_subkey(id).unwrap().0;
        key.set_value("", &text).unwrap();
        key.create_subkey("Child")
            .unwrap()
            .0
            .set_value("data", &42u32)
            .unwrap();
    };
    seed(&user, BAIDU, "百度网盘");
    seed(&machine, THUNDER, "迅雷下载");
    seed(&user, DOWNLOADS, "迅雷下载");
    seed(&machine, UNKNOWN, "Other application");
    // This isolated process has synthetic registry hives, not a desktop.
    let entries = namespace::registrations().unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].name, "百度网盘");
    assert!(!entries[0].requires_admin);
    assert!(entries[1].requires_admin);
    // No matching registration means no Shell query in these private hives.
    let absent = [
        DOWNLOADS.into(),
        UNKNOWN.into(),
        "{FE4059D0-96CE-4020-B944-C3194524E3C0}".into(),
        format!(r"{BAIDU}\Child"),
    ];
    assert!(namespace::scan_selected(&absent).unwrap().is_empty());
    for id in &absent {
        assert!(namespace::set_hidden(id, true).is_err());
    }
    for (parent, id) in [(&user, BAIDU), (&machine, THUNDER)] {
        let backup = format!("WinTools.Disabled.{id}");
        namespace::set_hidden(&id.to_ascii_lowercase(), true).unwrap();
        namespace::set_hidden(id, true).unwrap();
        let current = namespace::registrations().unwrap();
        assert_eq!(current.len(), 2);
        assert!(
            current
                .iter()
                .all(|e| e.hidden == (e.id == id) && e.hidden == e.can_restore)
        );
        assert_eq!(
            parent.open_subkey(id).unwrap_err().kind(),
            ErrorKind::NotFound
        );
        assert!(parent.open_subkey(&backup).is_ok());
        namespace::set_hidden(id, false).unwrap();
        let child = parent.open_subkey(format!(r"{id}\Child")).unwrap();
        assert_eq!(child.get_value::<u32, _>("data").unwrap(), 42);
        assert_eq!(
            parent.open_subkey(&backup).unwrap_err().kind(),
            ErrorKind::NotFound
        );
    }
    for hide in [true, false] {
        let request = Request {
            target: Target::Entries(vec![BAIDU.to_string(), THUNDER.to_string()]),
            hide,
        };
        // These are private, writable test hives. Never elevate a test process.
        assert!(matches!(
            actions::execute(&request, false, 0),
            Ok(Outcome::Completed)
        ));
        let entries = namespace::registrations().unwrap();
        assert_eq!(entries.len(), 2);
        assert!(
            entries
                .iter()
                .all(|e| e.hidden == hide && e.can_restore == hide)
        );
    }
    // One logical entry can have both machine-wide and per-user registrations.
    // A conflicting reinstall in either scope must stop the whole restore.
    seed(&machine, BAIDU, "machine");
    namespace::set_hidden(BAIDU, true).unwrap();
    seed(&user, BAIDU, "reinstalled");
    assert!(namespace::set_hidden(BAIDU, false).is_err());
    let label = |parent: &RegKey, id: &str| {
        parent
            .open_subkey(id)
            .unwrap()
            .get_value::<String, _>("")
            .unwrap()
    };
    assert_eq!(label(&user, BAIDU), "reinstalled");
    let backup = format!("WinTools.Disabled.{BAIDU}");
    assert_eq!(label(&user, &backup), "百度网盘");
    assert_eq!(label(&machine, &backup), "machine");
    assert_eq!(label(&user, DOWNLOADS), "迅雷下载");
    assert_eq!(label(&machine, UNKNOWN), "Other application");
}
