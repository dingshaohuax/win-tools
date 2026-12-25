//! Only target private copies of this test executable, never installed applications.
#![cfg(windows)]

use std::{
    env, fs,
    hash::{BuildHasher, RandomState},
    io::{self, BufRead, Write},
    os::windows::{io::AsRawHandle, process::CommandExt},
    path::PathBuf,
    process::{self, Child, Command, ExitStatus, Stdio},
    ptr::{null, null_mut},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use win_tools::{
    running::Plan,
    startup::{Entry, Source},
};
use windows_sys::{
    Win32::{
        Foundation::WAIT_OBJECT_0,
        System::Threading::{CREATE_NO_WINDOW, WaitForSingleObject},
        UI::WindowsAndMessaging::*,
    },
    core::w,
};

const ROLE: &str = "WINTOOLS_RUNNING_TEST_CHILD";
const READY: &str = "WINTOOLS_CHILD_READY";

fn serve(role: &str) {
    // A hidden, unowned top-level window receives WM_CLOSE without showing UI.
    let window = if role == "background" {
        null_mut()
    } else {
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                w!("STATIC"),
                w!("WinTools test"),
                WS_OVERLAPPED,
                0,
                0,
                1,
                1,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            )
        };
        assert!(!hwnd.is_null());
        hwnd
    };
    println!("{READY}");
    io::stdout().flush().unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        if !window.is_null() {
            // PeekMessage also dispatches synchronous messages sent to our window.
            unsafe {
                let mut msg = MSG::default();
                if PeekMessageW(&mut msg, window, WM_CLOSE, WM_CLOSE, PM_REMOVE) != 0 {
                    DestroyWindow(window);
                    return;
                }
                if IsWindow(window) == 0 {
                    return;
                }
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
    // A lost test runner must never leave a child behind.
    process::exit(124);
}

struct Fixture {
    path: PathBuf,
    child: Option<Child>,
}

impl Fixture {
    fn spawn(token: &str, role: &str, basename: &str) -> Self {
        // TEMP can have an 8.3 alias. Use the long DOS path for process matching.
        let temp = env::temp_dir().canonicalize().unwrap();
        let temp = temp.to_str().unwrap();
        let temp = temp.strip_prefix(r"\\?\").unwrap_or(temp);
        assert_eq!(temp.as_bytes().get(1), Some(&b':'));
        let dir = PathBuf::from(temp).join(format!("{token}-{role}"));
        fs::create_dir(&dir).unwrap();
        let path = dir.join(format!("{token}-{basename}.exe"));
        let mut file = fs::File::create_new(&path).unwrap();
        let mut copy = Self { path, child: None };
        io::copy(
            &mut fs::File::open(env::current_exe().unwrap()).unwrap(),
            &mut file,
        )
        .unwrap();
        drop(file);
        let child = Command::new(&copy.path)
            .args(["--exact", "exit_only_the_selected_copies", "--nocapture"])
            .creation_flags(CREATE_NO_WINDOW)
            .env(ROLE, role)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        copy.child = Some(child);
        let stdout = copy.child.as_mut().unwrap().stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            for line in io::BufReader::new(stdout).lines().map_while(Result::ok) {
                if line.ends_with(READY) {
                    let _ = tx.send(());
                }
            }
        });
        rx.recv_timeout(Duration::from_secs(5))
            .expect("child did not start");
        copy
    }

    fn entry(&self, name: &str) -> Entry {
        Entry {
            id: name.into(),
            source: Source::UserRun,
            key_name: name.into(),
            name: name.into(),
            publisher: "Test".into(),
            path: self.path.clone(),
            enabled: Some(true),
        }
    }

    fn status(&mut self) -> Option<ExitStatus> {
        self.child.as_mut().unwrap().try_wait().unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(child) = &mut self.child {
            // Use only the handle returned by our own spawn, including on panic.
            let _ = child.kill();
            if unsafe { WaitForSingleObject(child.as_raw_handle(), 3000) } == WAIT_OBJECT_0 {
                let _ = child.wait();
            }
        }
        let _ = fs::remove_file(&self.path);
        let _ = fs::remove_dir(self.path.parent().unwrap());
    }
}

#[test]
fn exit_only_the_selected_copies() {
    if let Ok(role) = env::var(ROLE) {
        return serve(&role);
    }
    let token = format!(
        "WinTools-exit-{:016x}",
        RandomState::new().hash_one(process::id())
    );
    let mut background = Fixture::spawn(&token, "background", "worker");
    let mut decoy = Fixture::spawn(&token, "decoy", "worker");
    let mut window = Fixture::spawn(&token, "window", "window");
    // Disabling logon does not stop a running instance. Read-only entries and
    // lookalikes in another directory must remain outside this selection.
    let mut disabled = background.entry("Background");
    disabled.enabled = Some(false);
    let mut unknown = decoy.entry("ReadOnly");
    unknown.enabled = None;
    let mut plan =
        Plan::discover(&[disabled.clone(), disabled, unknown, window.entry("Window")]).unwrap();
    let mut names = plan.names();
    names.sort();
    assert_eq!(names, ["Background", "Window"]);

    plan.request_close();
    assert_eq!(plan.names(), ["Background"]);
    assert!(window.status().unwrap().success());
    assert!(background.status().is_none());
    assert!(decoy.status().is_none());

    plan.force_remaining();
    assert!(plan.names().is_empty());
    assert_ne!(
        background.status().unwrap().code(),
        Some(124),
        "child timed out"
    );
    assert!(decoy.status().is_none());
}

#[test]
#[ignore = "Read-only inspection of live applications on a Windows desktop"]
fn inspect_running_only() {
    let apps = win_tools::startup::scan().unwrap();
    let names = Plan::discover(&apps).unwrap().names();
    assert!(
        names
            .iter()
            .all(|name| apps.iter().any(|a| &a.name == name && a.enabled.is_some()))
    );
    eprintln!(
        "{} startup entries, {} running applications",
        apps.len(),
        names.len()
    );
}
