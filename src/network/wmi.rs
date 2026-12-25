//! Use the local NetAdapter provider for both discovery and changes. In
//! particular, a disabled adapter must still appear in the next enumeration.
use super::{Adapter, Kind};
use windows::{
    Win32::{
        Foundation::{E_UNEXPECTED, S_FALSE},
        System::{
            Com::*,
            Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE},
            Variant::VARIANT,
            Wmi::*,
        },
    },
    core::{BSTR, GUID, PCWSTR, Result as WinResult, w},
};

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

pub(super) struct Session {
    service: IWbemServices,
    // Drop the proxy before uninitializing this thread's apartment.
    _apartment: Apartment,
}

pub(super) struct Device {
    pub info: Adapter,
    path: BSTR,
}

#[cfg(test)]
impl Device {
    pub fn fixture(info: Adapter) -> Self {
        Self {
            info,
            path: BSTR::new(),
        }
    }
}

fn property(object: &IWbemClassObject, name: PCWSTR) -> WinResult<VARIANT> {
    let mut value = VARIANT::default();
    // SAFETY: callers supply static wide names. VARIANT owns the result.
    unsafe { object.Get(name, 0, &mut value, None, None)? };
    Ok(value)
}

fn read_error(error: windows::core::Error) -> String {
    format!("无法通过 Windows 读取网络适配器。\n{error}")
}

impl Session {
    pub fn open() -> Result<Self, String> {
        Self::connect().map_err(read_error)
    }

    fn connect() -> WinResult<Self> {
        // SAFETY: the proxy and its objects stay on this thread. Use the
        // caller's token and only the local, fixed CIM namespace.
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            let apartment = Apartment;
            let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)?;
            let empty = BSTR::new();
            let service = locator.ConnectServer(
                &BSTR::from(r"ROOT\StandardCimv2"),
                &empty,
                &empty,
                &empty,
                WBEM_FLAG_CONNECT_USE_MAX_WAIT.0,
                &empty,
                None,
            )?;
            CoSetProxyBlanket(
                &service,
                RPC_C_AUTHN_WINNT,
                RPC_C_AUTHZ_NONE,
                None,
                RPC_C_AUTHN_LEVEL_CALL,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOAC_NONE,
            )?;
            Ok(Self {
                service,
                _apartment: apartment,
            })
        }
    }

    pub fn devices(&self) -> Result<Vec<Device>, String> {
        self.query().map_err(read_error)
    }

    fn query(&self) -> WinResult<Vec<Device>> {
        // Exclude Bluetooth PAN (physical medium 10), even if a driver
        // presents it to Windows as an Ethernet interface.
        const QUERY: &str = "SELECT * FROM MSFT_NetAdapter WHERE HardwareInterface = TRUE \
            AND Virtual = FALSE AND Hidden = FALSE AND NdisPhysicalMedium <> 10 \
            AND (InterfaceType = 6 OR InterfaceType = 71)";
        let rows = unsafe {
            self.service.ExecQuery(
                &BSTR::from("WQL"),
                &BSTR::from(QUERY),
                WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY | WBEM_FLAG_ENSURE_LOCATABLE,
                None,
            )?
        };
        let mut devices = Vec::new();
        loop {
            let mut row = [None];
            let mut returned = 0;
            // Request one object at a time. A timeout is not an empty list.
            let hr = unsafe { rows.Next(5000, &mut row, &mut returned) };
            if hr == S_FALSE {
                return Ok(devices);
            }
            hr.ok()?;
            let object = row[0].as_ref().ok_or(E_UNEXPECTED)?;
            let number = |name| u32::try_from(&property(object, name)?);
            let string = |name| BSTR::try_from(&property(object, name)?);
            let kind = match number(w!("InterfaceType"))? {
                6 => Kind::Wired,
                71 => Kind::Wireless,
                _ => continue,
            };
            let operational = number(w!("InterfaceOperationalStatus"))?;
            if operational == 6 {
                // Not present
                continue;
            }
            let enabled = match number(w!("InterfaceAdminStatus"))? {
                1 => Some(true),
                2 => Some(false),
                _ => None,
            };
            let guid = string(w!("InterfaceGuid"))?.to_string();
            let id = GUID::try_from(guid.trim_matches(['{', '}']))?;
            devices.push(Device {
                info: Adapter {
                    kind,
                    id,
                    name: string(w!("InterfaceDescription"))?.to_string(),
                    enabled,
                    connected: operational == 1,
                },
                path: string(w!("__RELPATH"))?,
            });
        }
    }

    pub fn set_enabled(&self, device: &Device, enable: bool) -> Result<(), String> {
        let method = if enable { "Enable" } else { "Disable" };
        let action = if enable { "启用" } else { "禁用" };
        let error = format!(
            "无法{action}网卡“{}”。请检查刷新后的状态。",
            device.info.name
        );
        let mut output = None;
        // Only use the instance path from the current local query, never an
        // adapter name, command-line string or caller-supplied WMI path.
        unsafe {
            self.service.ExecMethod(
                &device.path,
                &BSTR::from(method),
                WBEM_FLAG_RETURN_WBEM_COMPLETE,
                None,
                None,
                Some(&mut output),
                None,
            )
        }
        .map_err(|e| format!("{error}\n{e}"))?;
        let code = output
            .ok_or_else(|| windows::core::Error::from(E_UNEXPECTED))
            .and_then(|result| u32::try_from(&property(&result, w!("ReturnValue"))?))
            .map_err(|e| format!("{error}\n{e}"))?;
        if code != 0 {
            return Err(format!("{error}\nWindows 错误代码 {code}"));
        }
        Ok(())
    }
}
