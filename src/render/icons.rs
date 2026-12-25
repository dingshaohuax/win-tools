//! Only paths to local executables checked by the startup scanner reach here.
use std::{
    cell::RefCell,
    collections::HashMap,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr::null_mut,
    rc::Rc,
};
use windows_sys::Win32::{
    Foundation::RECT,
    Graphics::Gdi::HDC,
    UI::WindowsAndMessaging::{DI_NORMAL, DestroyIcon, DrawIconEx, HICON, PrivateExtractIconsW},
};

pub(super) const FALLBACK: &str = r##"
<rect width="32" height="32" rx="9" fill="#e7f0ff"/>
<rect x="6" y="7" width="20" height="18" rx="3" fill="#4383ec"/>
<path fill="#fff" d="M8 13h16v9q0 1-1 1H9q-1 0-1-1Z"/>
<circle cx="10" cy="10" r="1" fill="white"/>
<circle cx="13" cy="10" r="1" fill="white"/>
"##;

pub(super) struct Icon(HICON);

impl Drop for Icon {
    fn drop(&mut self) {
        unsafe {
            DestroyIcon(self.0);
        }
    }
}

impl Icon {
    fn extract(path: &Path, size: i32) -> Option<Self> {
        // A nonzero high word requests a second icon and needs two slots.
        if !(1..=u16::MAX as i32).contains(&size) {
            return None;
        }
        let file: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut handle = null_mut();
        // One output slot for exactly one size. No executable code is loaded.
        let count = unsafe {
            PrivateExtractIconsW(file.as_ptr(), 0, size, size, &mut handle, null_mut(), 1, 0)
        };
        if count != 1 || handle.is_null() {
            return None;
        }
        Some(Self(handle))
    }

    pub(super) fn draw(&self, dc: HDC, rect: RECT) {
        unsafe {
            DrawIconEx(
                dc,
                rect.left,
                rect.top,
                self.0,
                rect.right - rect.left,
                rect.bottom - rect.top,
                0,
                null_mut(),
                DI_NORMAL,
            );
        }
    }
}

// Repaints on hover and focus reuse both successful and failed lookups. A
// frame holds a reference until drawing finishes, even across cache eviction.
type Cache = HashMap<(PathBuf, i32), Option<Rc<Icon>>>;
thread_local! {
    static CACHE: RefCell<Cache> = RefCell::new(Cache::new());
}

pub(super) fn get(path: PathBuf, size: i32) -> Option<Rc<Icon>> {
    CACHE.with_borrow_mut(|cache| {
        let key = (path, size);
        if let Some(icon) = cache.get(&key) {
            return icon.clone();
        }
        if cache.len() >= 64 {
            cache.clear();
        }
        let icon = Icon::extract(&key.0, size).map(Rc::new);
        cache.insert(key, icon.clone());
        icon
    })
}
