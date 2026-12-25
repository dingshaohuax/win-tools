//! Enumerate the immediate children of the Windows "This PC" shell folder.
//! Display names can be localized or duplicated, and a parsing path may be a
//! filesystem path (e.g. Baidu Netdisk). Match the child CLSID directly.
use std::{collections::HashSet, ptr::null_mut};
use windows::{
    Win32::{
        Foundation::{E_UNEXPECTED, HWND, S_FALSE},
        System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize},
        UI::Shell::{
            BHID_SFObject, FOLDERID_ComputerFolder, IShellFolder, IShellItem, KF_FLAG_DEFAULT,
            SHCONTF_FOLDERS, SHCONTF_NONFOLDERS, SHDESCRIPTIONID, SHDID_ROOT_REGITEM,
            SHGDFIL_DESCRIPTIONID, SHGetDataFromIDListW, SHGetKnownFolderItem,
        },
    },
    core::{GUID, Result},
};

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}

pub(super) fn visible_ids() -> Result<HashSet<GUID>> {
    // All COM interfaces are dropped before the apartment guard. No hidden
    // items, navigation-pane-only entries, or recursive enumeration.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let _apartment = Apartment;
        let pc: IShellItem = SHGetKnownFolderItem(&FOLDERID_ComputerFolder, KF_FLAG_DEFAULT, None)?;
        let folder: IShellFolder = pc.BindToHandler(None, &BHID_SFObject)?;
        let flags = (SHCONTF_FOLDERS.0 | SHCONTF_NONFOLDERS.0) as u32;
        let mut items = None;
        let mut visible = HashSet::new();
        let hr = folder.EnumObjects(HWND::default(), flags, &mut items);
        if hr == S_FALSE {
            return Ok(visible);
        }
        hr.ok()?;
        let items = items.ok_or(E_UNEXPECTED)?;
        loop {
            let mut child = [null_mut()];
            let hr = items.Next(&mut child, None);
            if hr == S_FALSE {
                break;
            }
            hr.ok()?;
            if child[0].is_null() {
                return Err(E_UNEXPECTED.into());
            }
            let mut info = SHDESCRIPTIONID::default();
            let result = SHGetDataFromIDListW(
                &folder,
                child[0],
                SHGDFIL_DESCRIPTIONID,
                (&raw mut info).cast(),
                size_of::<SHDESCRIPTIONID>() as i32,
            );
            CoTaskMemFree(Some(child[0].cast()));
            // Physical devices and drive letters must never become edit targets.
            if result.is_ok() && info.dwDescriptionId == SHDID_ROOT_REGITEM.0 as u32 {
                visible.insert(info.clsid);
            }
        }
        Ok(visible)
    }
}
