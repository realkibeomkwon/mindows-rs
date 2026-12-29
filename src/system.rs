use std::{
    cell::{Cell, RefCell},
    ptr::{null, null_mut},
    sync::atomic::{AtomicBool, Ordering},
};
use windows::Win32::{
    Media::Audio::{
        eMultimedia, eRender, EDataFlow, ERole, Endpoints::IAudioEndpointVolume,
        IMMDeviceEnumerator, IMMNotificationClient, IMMNotificationClient_Impl, MMDeviceEnumerator,
        DEVICE_STATE,
    },
    System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    },
};
use windows_sys::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::{POINT, RECT},
        Graphics::Gdi::*,
        NetworkManagement::IpHelper::*,
        UI::{
            Shell::ShellExecuteW,
            WindowsAndMessaging::{SW_SHOWNORMAL, WM_LBUTTONUP, WM_RBUTTONUP},
        },
    },
};

thread_local! {
    static OUTPUT: RefCell<Option<IAudioEndpointVolume>> = const { RefCell::new(None) };
    static WATCHING: Cell<bool> = const { Cell::new(false) };
    static LEVEL: Cell<Option<u8>> = const { Cell::new(None) };
    static WIFI: Cell<(Option<std::time::Instant>,u8)> = const { Cell::new((None,0)) };
    static GLYPHS: Cell<[u16; 2]> = const { Cell::new([0xf384, 0xe767]) };
    static WHEEL_REST: Cell<i32> = const { Cell::new(0) };
}

static OUTPUT_CHANGED: AtomicBool = AtomicBool::new(true);

#[windows_core::implement(IMMNotificationClient)]
struct OutputChanges;

impl IMMNotificationClient_Impl for OutputChanges_Impl {
    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        role: ERole,
        _: &windows_core::PCWSTR,
    ) -> windows_core::Result<()> {
        if flow == eRender && role == eMultimedia {
            OUTPUT_CHANGED.store(true, Ordering::Relaxed);
        }
        Ok(())
    }
    fn OnDeviceStateChanged(
        &self,
        _: &windows_core::PCWSTR,
        _: DEVICE_STATE,
    ) -> windows_core::Result<()> {
        Ok(())
    }
    fn OnDeviceAdded(&self, _: &windows_core::PCWSTR) -> windows_core::Result<()> {
        Ok(())
    }
    fn OnDeviceRemoved(&self, _: &windows_core::PCWSTR) -> windows_core::Result<()> {
        Ok(())
    }
    fn OnPropertyValueChanged(
        &self,
        _: &windows_core::PCWSTR,
        _: &windows::Win32::Foundation::PROPERTYKEY,
    ) -> windows_core::Result<()> {
        Ok(())
    }
}

pub struct Audio(Option<(IMMDeviceEnumerator, IMMNotificationClient)>);

impl Audio {
    pub unsafe fn start() -> Option<Self> {
        if CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_err() {
            return None;
        }
        let devices: windows_core::Result<IMMDeviceEnumerator> =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER);
        Some(Self(devices.ok().and_then(|devices| {
            let callback: IMMNotificationClient = OutputChanges.into();
            devices
                .RegisterEndpointNotificationCallback(&callback)
                .ok()?;
            WATCHING.set(true);
            Some((devices, callback))
        })))
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        unsafe {
            if let Some((devices, callback)) = self.0.take() {
                let _ = devices.UnregisterEndpointNotificationCallback(&callback);
            }
            WATCHING.set(false);
            OUTPUT.take();
            CoUninitialize()
        }
    }
}

unsafe fn speakers() -> windows::core::Result<IAudioEndpointVolume> {
    let devices: IMMDeviceEnumerator =
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER)?;
    devices
        .GetDefaultAudioEndpoint(eRender, eMultimedia)?
        .Activate(CLSCTX_INPROC_SERVER, None)
}

fn volume_glyph(level: f32, muted: bool) -> u16 {
    match (level * 100.0).round() as i32 {
        _ if muted => 0xe74f,
        0 => 0xe992,
        1..=33 => 0xe993,
        34..=66 => 0xe994,
        _ => 0xe995,
    }
}

unsafe fn network_glyph() -> u16 {
    let mut row = MIB_IFROW::default();
    // Query the default IPv4 route without making a network request.
    if GetBestInterface(0, &mut row.dwIndex) != 0
        || GetIfEntry(&mut row) != 0
        || !matches!(
            row.dwOperStatus,
            IF_OPER_STATUS_CONNECTED | IF_OPER_STATUS_OPERATIONAL
        )
    {
        return 0xf384;
    }
    match row.dwType {
        IF_TYPE_ETHERNET_CSMACD => 0xe839,
        IF_TYPE_IEEE80211 => 0xe701,
        IF_TYPE_SOFTWARE_LOOPBACK => 0xf384,
        _ => 0xf385,
    }
}

pub unsafe fn refresh() -> bool {
    let previous = LEVEL.take();
    if !WATCHING.get() || OUTPUT_CHANGED.swap(false, Ordering::Relaxed) {
        OUTPUT.take();
    }
    let sound = OUTPUT.take().map_or_else(|| speakers(), Ok).and_then(|v| {
        let value = v.GetMasterVolumeLevelScalar()?;
        let muted = v.GetMute()?.as_bool();
        LEVEL.set(Some((value * 100.).round() as u8));
        OUTPUT.replace(Some(v));
        Ok(volume_glyph(value, muted))
    });
    let next = [network_glyph(), sound.unwrap_or(0xe767)];
    GLYPHS.replace(next) != next || previous != LEVEL.get()
}

pub fn online() -> bool {
    GLYPHS.get()[0] != 0xf384
}

pub fn volume() -> (Option<u8>, Option<u8>) {
    (
        LEVEL.get(),
        match GLYPHS.get()[1] {
            0xe74f => None,
            0xe993 => Some(1),
            0xe994 => Some(2),
            0xe995 => Some(3),
            _ => Some(0),
        },
    )
}

pub unsafe fn network() -> Option<u8> {
    match GLYPHS.get()[0] {
        0xe839 => return None,
        0xf384 => return Some(0),
        _ => {}
    }
    let (at, bars) = WIFI.get();
    if at.is_some_and(|t| t.elapsed().as_secs() < 5) {
        return Some(bars);
    }
    let bars = match signal() {
        None => 0,
        Some(0..=33) => 1,
        Some(34..=66) => 2,
        _ => 3,
    };
    WIFI.set((Some(std::time::Instant::now()), bars));
    Some(bars)
}

unsafe fn signal() -> Option<u32> {
    use windows_sys::Win32::NetworkManagement::WiFi::*;
    let (mut handle, mut version, mut list) = (null_mut(), 0, null_mut());
    if WlanOpenHandle(2, null(), &mut version, &mut handle) != 0 {
        return None;
    }
    let mut result = None;
    if WlanEnumInterfaces(handle, null(), &mut list) == 0 {
        for i in 0..(*list).dwNumberOfItems as usize {
            let iface = &*(*list).InterfaceInfo.as_ptr().add(i);
            if iface.isState != wlan_interface_state_connected {
                continue;
            }
            let (mut size, mut data) = (0, null_mut());
            if WlanQueryInterface(
                handle,
                &iface.InterfaceGuid,
                wlan_intf_opcode_current_connection,
                null(),
                &mut size,
                &mut data,
                null_mut(),
            ) == 0
            {
                if size as usize >= size_of::<WLAN_CONNECTION_ATTRIBUTES>() {
                    result = Some(
                        (*data.cast::<WLAN_CONNECTION_ATTRIBUTES>())
                            .wlanAssociationAttributes
                            .wlanSignalQuality,
                    );
                }
                WlanFreeMemory(data);
                break;
            }
        }
        WlanFreeMemory(list.cast());
    }
    WlanCloseHandle(handle, null());
    result
}

pub unsafe fn draw(dc: HDC, cell: i32) {
    let font = CreateFontW(
        -cell / 2,
        0,
        0,
        0,
        400,
        0,
        0,
        0,
        DEFAULT_CHARSET.into(),
        0,
        0,
        CLEARTYPE_QUALITY.into(),
        0,
        w!("Segoe Fluent Icons"),
    );
    if font.is_null() {
        return;
    }
    let old = SelectObject(dc, font);
    let mode = SetBkMode(dc, TRANSPARENT as i32);
    let color = SetTextColor(dc, GetSysColor(COLOR_WINDOWTEXT));
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: cell,
        bottom: cell,
    };
    for glyph in GLYPHS.get() {
        DrawTextW(
            dc,
            &glyph,
            1,
            &mut rect,
            DT_CENTER | DT_SINGLELINE | DT_VCENTER,
        );
        rect.left += cell;
        rect.right += cell;
    }
    SetTextColor(dc, color);
    SetBkMode(dc, mode);
    SelectObject(dc, old);
    DeleteObject(font);
}

unsafe fn launch(uri: PCWSTR) -> bool {
    ShellExecuteW(null_mut(), null(), uri, null(), null(), SW_SHOWNORMAL) as isize > 32
}

pub unsafe fn click(index: usize, msg: u32, _p: POINT) {
    let ok = match (index, msg) {
        (0, WM_LBUTTONUP) if launch(w!("ms-availablenetworks:")) => true,
        (0, WM_LBUTTONUP | WM_RBUTTONUP) => launch(w!("ms-settings:network")),
        (1, WM_LBUTTONUP) if launch(w!("ms-settings:apps-volume")) => true,
        (1, WM_LBUTTONUP | WM_RBUTTONUP) => launch(w!("ms-settings:sound")),
        _ => return,
    };
    if !ok {
        eprintln!("Could not launch system control {index}");
    }
}

fn wheel_step(delta: i16) -> i32 {
    let total = WHEEL_REST.get() + i32::from(delta);
    WHEEL_REST.set(total % 60);
    total / 60
}

pub unsafe fn wheel(delta: i16) {
    let step = wheel_step(delta);
    if step == 0 {
        return;
    }
    let result = speakers().and_then(|v| {
        let current = (v.GetMasterVolumeLevelScalar()? * 100.0).round() as i32;
        v.SetMasterVolumeLevelScalar((current + step).clamp(0, 100) as f32 / 100.0, null())?;
        if step > 0 {
            v.SetMute(false, null())?;
        }
        Ok(())
    });
    if let Err(e) = result {
        eprintln!("Could not adjust volume: {e}");
    }
}

#[test]
fn volume_steps_and_thresholds() {
    assert_eq!(wheel_step(30), 0);
    assert_eq!(wheel_step(90), 2);
    assert_eq!(wheel_step(-120), -2);
    assert_eq!(volume_glyph(0.33, false), 0xe993);
    assert_eq!(volume_glyph(0.34, false), 0xe994);
    assert_eq!(volume_glyph(0.67, false), 0xe995);
    assert_eq!(volume_glyph(0.67, true), 0xe74f);
    let previous = GLYPHS.replace([0, volume_glyph(0., true)]);
    assert_eq!(volume().1, None);
    GLYPHS.set([0, volume_glyph(0., false)]);
    assert_eq!(volume().1, Some(0));
    GLYPHS.set(previous);
}

#[test]
#[ignore = "requires a default IPv4 route and an active audio output"]
fn installed_system_controls() {
    unsafe {
        let _audio = Audio::start().expect("COM initialization");
        refresh();
        let [network, sound] = GLYPHS.get();
        eprintln!("network={network:x} volume={sound:x}");
        assert_ne!(network, 0xf384);
        assert_ne!(sound, 0xe767);
        assert!(WATCHING.get());
        let first = OUTPUT.with_borrow(Clone::clone).unwrap();
        refresh();
        assert!(OUTPUT.with_borrow(|v| v.as_ref() == Some(&first)));
        let changes: IMMNotificationClient = OutputChanges.into();
        changes
            .OnDefaultDeviceChanged(eRender, eMultimedia, windows_core::PCWSTR::null())
            .unwrap();
        assert!(OUTPUT_CHANGED.load(Ordering::Relaxed));
        refresh();
        assert!(!OUTPUT_CHANGED.load(Ordering::Relaxed));
        assert!(volume().0.is_some());
    }
}
