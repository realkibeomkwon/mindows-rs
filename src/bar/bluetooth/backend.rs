use std::ptr::null_mut;
use windows::{
    Devices::{
        Bluetooth::{BluetoothDevice, BluetoothLEDevice},
        Enumeration::{DeviceInformation, DeviceInformationKind},
        Radios::{Radio, RadioAccessStatus, RadioKind, RadioState},
    },
    Foundation::IPropertyValue,
    Win32::{
        Devices::FunctionDiscovery::PKEY_Device_ContainerId,
        Foundation::ERROR_NOT_FOUND,
        Media::{Audio::*, KernelStreaming::*},
        System::{
            Com::{
                CoCreateInstance, CoTaskMemFree,
                StructuredStorage::{PropVariantClear, PropVariantToGUID},
                CLSCTX_INPROC_SERVER, STGM_READ,
            },
            WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED},
        },
    },
};
use windows_collections::IIterable;
use windows_core::{Array, Interface, HSTRING, PCWSTR};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Kind {
    Mouse,
    Keyboard,
    Audio,
    Other,
}

#[derive(PartialEq)]
pub(super) struct Device {
    pub id: String,
    pub name: String,
    pub connected: bool,
    pub battery: Option<u8>,
    pub kind: Kind,
}

#[derive(PartialEq)]
pub(super) struct State {
    pub enabled: bool,
    pub devices: Vec<Device>,
}

fn run<T>(f: impl FnOnce() -> windows_core::Result<T>) -> Result<T, String> {
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(|e| e.to_string())?;
    let result = f();
    unsafe { RoUninitialize() };
    result.map_err(|e| e.to_string())
}

fn radio() -> windows_core::Result<Radio> {
    Radio::GetRadiosAsync()?
        .join()?
        .into_iter()
        .find(|r| r.Kind() == Ok(RadioKind::Bluetooth))
        .ok_or_else(|| {
            windows_core::Error::new(
                ERROR_NOT_FOUND.to_hresult(),
                "Bluetooth 어댑터를 찾을 수 없습니다.",
            )
        })
}

pub(super) fn power(on: bool) -> Result<(), String> {
    let state = if on { RadioState::On } else { RadioState::Off };
    let status = run(|| {
        let access = Radio::RequestAccessAsync()?.join()?;
        if access != RadioAccessStatus::Allowed {
            return Ok(access);
        }
        radio()?.SetStateAsync(state)?.join()
    })?;
    if status == RadioAccessStatus::Allowed {
        Ok(())
    } else {
        Err("Bluetooth 변경 권한이 없습니다.".into())
    }
}

fn property(item: &DeviceInformation, key: &str) -> windows_core::Result<IPropertyValue> {
    item.Properties()?.Lookup(&key.into())?.cast()
}

fn enrich(devices: &mut [Device]) -> windows_core::Result<()> {
    // Windows exposes battery and category on the PnP device, not the pairing endpoint.
    const CATEGORY: &str = "{78c34fc8-104a-4aca-9ea4-524d52996e57} 90";
    const BATTERY: &str = "{104EA319-6EE2-4701-BD47-8DDBF425BBE5} 2";
    const ID: &str = "System.Devices.ContainerId";
    let props: IIterable<HSTRING> = vec![ID.into(), CATEGORY.into(), BATTERY.into()].into();
    let items = DeviceInformation::FindAllAsyncWithKindAqsFilterAndAdditionalProperties(
        &"System.Devices.ClassGuid:=\"{e0cbf06c-cd8b-4647-bb8a-263b43f0f974}\"".into(),
        &props,
        DeviceInformationKind::Device,
    )?
    .join()?;
    for item in items {
        let Ok(id) = property(&item, ID).and_then(|p| p.GetGuid()) else {
            continue;
        };
        let id = format!("{id:?}");
        let Some(device) = devices.iter_mut().find(|d| d.id == id) else {
            continue;
        };
        if let Ok(level @ 0..=100) = property(&item, BATTERY).and_then(|p| p.GetUInt8()) {
            device.battery = Some(level);
        }
        let mut categories = Array::new();
        if property(&item, CATEGORY)
            .and_then(|p| p.GetStringArray(&mut categories))
            .is_ok()
        {
            for category in categories.as_slice() {
                device.kind = match category.to_string().as_str() {
                    "Input.Mouse" => Kind::Mouse,
                    "Input.Keyboard" => Kind::Keyboard,
                    s if s.starts_with("Audio.") => Kind::Audio,
                    _ => continue,
                };
                break;
            }
        }
    }
    Ok(())
}

pub(super) fn load() -> Result<State, String> {
    run(|| {
        let enabled = radio()?.State()? == RadioState::On;
        let mut devices: Vec<Device> = Vec::new();
        if enabled {
            const ID: &str = "System.Devices.Aep.ContainerId";
            const CONNECTED: &str = "System.Devices.Aep.IsConnected";
            let props: IIterable<HSTRING> = vec![ID.into(), CONNECTED.into()].into();
            for selector in [
                BluetoothDevice::GetDeviceSelectorFromPairingState(true)?,
                BluetoothLEDevice::GetDeviceSelectorFromPairingState(true)?,
            ] {
                let items =
                    DeviceInformation::FindAllAsyncWithKindAqsFilterAndAdditionalProperties(
                        &selector,
                        &props,
                        DeviceInformationKind::AssociationEndpoint,
                    )?
                    .join()?;
                for item in items {
                    let Ok(id) = property(&item, ID).and_then(|p| p.GetGuid()) else {
                        continue;
                    };
                    let id = format!("{id:?}");
                    let Ok(connected) = property(&item, CONNECTED).and_then(|p| p.GetBoolean())
                    else {
                        continue;
                    };
                    if let Some(existing) = devices.iter_mut().find(|d| d.id == id) {
                        existing.connected |= connected;
                    } else {
                        devices.push(Device {
                            id,
                            name: item.Name()?.to_string(),
                            connected,
                            battery: None,
                            kind: Kind::Other,
                        });
                    }
                }
            }
            let _ = enrich(&mut devices);
            devices.sort_by_key(|d| !d.connected);
        }
        Ok(State { enabled, devices })
    })
}

unsafe fn audio_filter(
    enumerator: &IMMDeviceEnumerator,
    endpoint: &IMMDevice,
    id: &str,
) -> windows_core::Result<Option<IKsControl>> {
    let mut value = endpoint
        .OpenPropertyStore(STGM_READ)?
        .GetValue(&PKEY_Device_ContainerId)?;
    let guid = PropVariantToGUID(&value);
    PropVariantClear(&mut value)?;
    if format!("{:?}", guid?) != id {
        return Ok(None);
    }
    let topology: IDeviceTopology = endpoint.Activate(CLSCTX_INPROC_SERVER, None)?;
    let path = topology.GetConnector(0)?.GetDeviceIdConnectedTo()?;
    let filter = enumerator.GetDevice(PCWSTR(path.0));
    CoTaskMemFree(Some(path.0.cast()));
    filter?.Activate(CLSCTX_INPROC_SERVER, None).map(Some)
}

pub(super) fn connect(id: &str, on: bool) -> Result<(), String> {
    let accepted = run(|| unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER)?;
        let endpoints = enumerator.EnumAudioEndpoints(
            eAll,
            DEVICE_STATE(DEVICE_STATE_ACTIVE.0 | DEVICE_STATE_UNPLUGGED.0),
        )?;
        let action = if on {
            KSPROPERTY_ONESHOT_RECONNECT
        } else {
            KSPROPERTY_ONESHOT_DISCONNECT
        };
        let property = KSIDENTIFIER {
            Anonymous: KSIDENTIFIER_0 {
                Anonymous: KSIDENTIFIER_0_0 {
                    Set: KSPROPSETID_BtAudio,
                    Id: action.0 as u32,
                    Flags: KSPROPERTY_TYPE_GET,
                },
            },
        };
        let mut accepted = false;
        for index in 0..endpoints.GetCount()? {
            let Ok(Some(filter)) = audio_filter(&enumerator, &endpoints.Item(index)?, id) else {
                continue;
            };
            let mut bytes = 0;
            accepted |= filter
                .KsProperty(
                    &property,
                    size_of::<KSIDENTIFIER>() as u32,
                    null_mut(),
                    0,
                    &mut bytes,
                )
                .is_ok();
        }
        Ok(accepted)
    })?;
    if accepted {
        Ok(())
    } else {
        Err("Bluetooth 설정에서 연결을 관리하세요.".into())
    }
}
