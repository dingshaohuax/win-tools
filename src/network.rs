//! Network switches operate on physical adapters, independent of link state.
mod wmi;

use std::{thread, time::Duration};
use windows::core::GUID;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Wired,
    Wireless,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Wired => "有线",
            Self::Wireless => "无线",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Adapter {
    pub kind: Kind,
    pub id: GUID,
    pub name: String,
    pub enabled: Option<bool>,
    pub connected: bool,
}

pub fn scan() -> Result<Vec<Adapter>, String> {
    Ok(wmi::Session::open()?
        .devices()?
        .into_iter()
        .map(|device| device.info)
        .collect())
}

/// A group is on if any member is enabled. Never write an unknown state
/// or include a disabled sibling in a request to turn the group off.
pub fn toggle(group: &[&Adapter]) -> Option<(bool, Vec<GUID>)> {
    if group.is_empty() || group.iter().any(|a| a.enabled.is_none()) {
        return None;
    }
    let disable = group.iter().any(|a| a.enabled == Some(true));
    let mut ids: Vec<_> = group
        .iter()
        .filter(|a| a.enabled == Some(disable))
        .map(|a| a.id)
        .collect();
    ids.sort_unstable_by_key(GUID::to_u128);
    Some((disable, ids))
}

pub(crate) fn set_enabled(kind: Kind, ids: &[GUID], enable: bool) -> Result<(), String> {
    let session = wmi::Session::open()?;
    apply(
        kind,
        ids,
        enable,
        || session.devices(),
        |device, enabled| session.set_enabled(device, enabled),
    )
}

fn apply(
    kind: Kind,
    ids: &[GUID],
    enable: bool,
    mut read: impl FnMut() -> Result<Vec<wmi::Device>, String>,
    mut write: impl FnMut(&wmi::Device, bool) -> Result<(), String>,
) -> Result<(), String> {
    let devices = read()?;
    let group: Vec<_> = devices
        .iter()
        .map(|d| &d.info)
        .filter(|a| a.kind == kind)
        .collect();
    // Repeat discovery after UAC. A replaced or newly enabled adapter must
    // never be switched on the strength of a previous list or interface index.
    if !matches!(toggle(&group), Some((disable, current)) if disable != enable && current == ids) {
        return Err("网卡或启用状态已变化，请检查刷新后的列表再操作。".into());
    }
    for device in devices
        .iter()
        .filter(|d| d.info.kind == kind && ids.contains(&d.info.id))
    {
        write(device, enable)?;
    }
    // Drivers can publish the new administrative status after the method returns.
    for attempt in 0..=10 {
        if attempt != 0 {
            thread::sleep(Duration::from_millis(200));
        }
        let current = read()?;
        if ids.iter().all(|id| {
            current
                .iter()
                .any(|d| d.info.id == *id && d.info.kind == kind && d.info.enabled == Some(enable))
        }) {
            return Ok(());
        }
    }
    Err("未能确认所有网卡的启用状态，请稍后按 F5 刷新。".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use Kind::{Wired, Wireless};

    // A synthetic provider only. These tests never connect to WMI.
    fn device(kind: Kind, id: u128, enabled: Option<bool>) -> wmi::Device {
        wmi::Device::fixture(Adapter {
            kind,
            id: GUID::from_u128(id),
            name: format!("网卡 {id}"),
            enabled,
            connected: false,
        })
    }

    #[test]
    fn toggling_a_mixed_group_only_writes_the_requested_devices_and_checks_the_result() {
        let mut switches = vec![];
        let mut reads = 0;
        apply(
            Wired,
            &[1.into(), 3.into()],
            false,
            || {
                reads += 1;
                Ok(vec![
                    device(Wired, 3, Some(reads == 1)),
                    device(Wireless, 2, Some(true)),
                    device(Wired, 1, Some(reads == 1)),
                    device(Wired, 4, Some(false)),
                ])
            },
            |d, enabled| {
                switches.push((d.info.id.to_u128(), enabled));
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(reads, 2);
        assert_eq!(switches, [(3, false), (1, false)]);

        let mut reads = 0;
        apply(
            Wireless,
            &[2.into()],
            true,
            || {
                reads += 1;
                Ok(vec![device(Wireless, 2, Some(reads > 1))])
            },
            |d, enabled| {
                switches.push((d.info.id.to_u128(), enabled));
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(reads, 2);
        assert_eq!(switches.last(), Some(&(2, true)));
    }

    #[test]
    fn stale_or_unavailable_adapters_reject_the_entire_request_before_writing() {
        for devices in [
            vec![],
            vec![device(Wired, 1, Some(true))],
            vec![device(Wireless, 1, None)],
            vec![device(Wireless, 1, Some(false))],
            vec![device(Wireless, 2, Some(true))],
            vec![
                device(Wireless, 1, Some(true)),
                device(Wireless, 2, Some(true)),
            ],
        ] {
            let mut first = Some(devices);
            assert!(
                apply(
                    Wireless,
                    &[1.into()],
                    false,
                    || Ok(first.take().unwrap()),
                    |_, _| panic!("stale write"),
                )
                .is_err()
            );
        }
    }
}
