use super::*;
use windows::{
    core::{implement, Interface, Result, GUID, HSTRING, PCWSTR},
    Foundation::{IPropertyValue, PropertyValue},
    Graphics::Effects::*,
    System::DispatcherQueueController,
    Win32::{
        Foundation::{E_INVALIDARG, E_NOTIMPL},
        System::WinRT::{Composition::ICompositorDesktopInterop, Graphics::Direct2D::*, *},
    },
    UI::Composition::{Desktop::DesktopWindowTarget, *},
};
use windows_numerics::Vector2;

const BLUR: GUID = GUID::from_u128(0x1feb6d69_2fe6_4ac9_8c58_1d7f93e7a6a5);
const SATURATION: GUID = GUID::from_u128(0x5cb2d9cf_327d_459f_a0ce_40c0b2086bf7);

#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
struct Effect {
    id: GUID,
    amount: f32,
    source: IGraphicsEffectSource,
}
impl IGraphicsEffectSource_Impl for Effect_Impl {}
impl IGraphicsEffect_Impl for Effect_Impl {
    fn Name(&self) -> Result<HSTRING> {
        Ok(HSTRING::new())
    }
    fn SetName(&self, _: &HSTRING) -> Result<()> {
        Ok(())
    }
}
impl IGraphicsEffectD2D1Interop_Impl for Effect_Impl {
    fn GetEffectId(&self) -> Result<GUID> {
        Ok(self.id)
    }
    fn GetNamedPropertyMapping(
        &self,
        _: &PCWSTR,
        _: *mut u32,
        _: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetPropertyCount(&self) -> Result<u32> {
        Ok(if self.id == BLUR { 3 } else { 1 })
    }
    fn GetProperty(&self, index: u32) -> Result<IPropertyValue> {
        match index {
            0 => PropertyValue::CreateSingle(self.amount)?.cast(),
            1 | 2 if self.id == BLUR => PropertyValue::CreateUInt32(1)?.cast(),
            _ => Err(E_INVALIDARG.into()),
        }
    }
    fn GetSourceCount(&self) -> Result<u32> {
        Ok(1)
    }
    fn GetSource(&self, index: u32) -> Result<IGraphicsEffectSource> {
        if index == 0 {
            Ok(self.source.clone())
        } else {
            Err(E_INVALIDARG.into())
        }
    }
}
thread_local! {static QUEUE:Option<DispatcherQueueController>=unsafe{
 CreateDispatcherQueueController(DispatcherQueueOptions{dwSize:size_of::<DispatcherQueueOptions>() as u32,threadType:DQTYPE_THREAD_CURRENT,apartmentType:DQTAT_COM_STA}).ok()
};}
pub struct Glass {
    hwnd: HWND,
    compositor: Compositor,
    target: DesktopWindowTarget,
    clip: CompositionRoundedRectangleGeometry,
    applied: (i32, i32, f32),
}
impl Glass {
    pub unsafe fn enabled() -> bool {
        use windows_sys::Win32::System::Registry::*;
        let mut enabled = 1u32;
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("EnableTransparency"),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&mut enabled as *mut u32).cast(),
            &mut 4,
        );
        enabled != 0
    }
    pub unsafe fn new(dpi: f32) -> Option<Self> {
        let hwnd = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            w!("Static"),
            null(),
            WS_POPUP,
            -20000,
            -20000,
            1,
            1,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        );
        if hwnd.is_null() {
            return None;
        }
        match Self::create(hwnd, dpi) {
            Ok(g) => Some(g),
            Err(error) => {
                eprintln!("Dock backdrop unavailable: {error}");
                DestroyWindow(hwnd);
                None
            }
        }
    }
    unsafe fn create(hwnd: HWND, dpi: f32) -> Result<Self> {
        QUEUE.with(|_| {});
        let compositor = Compositor::new()?;
        let interop: ICompositorDesktopInterop = compositor.cast()?;
        let target =
            interop.CreateDesktopWindowTarget(windows::Win32::Foundation::HWND(hwnd), true)?;
        let name = HSTRING::from("backdrop");
        let blur: IGraphicsEffectSource = Effect {
            id: BLUR,
            amount: 10. * dpi,
            source: CompositionEffectSourceParameter::Create(&name)?.cast()?,
        }
        .into();
        let sat: IGraphicsEffect = Effect {
            id: SATURATION,
            amount: 1.45,
            source: blur,
        }
        .into();
        let brush = compositor.CreateEffectFactory(&sat)?.CreateBrush()?;
        brush.SetSourceParameter(&name, &compositor.CreateBackdropBrush()?)?;
        let visual = compositor.CreateSpriteVisual()?;
        visual.SetRelativeSizeAdjustment(Vector2 { X: 1., Y: 1. })?;
        visual.SetBrush(&brush)?;
        let clip = compositor.CreateRoundedRectangleGeometry()?;
        visual.SetClip(&compositor.CreateGeometricClipWithGeometry(&clip)?)?;
        target.SetRoot(&visual)?;
        Ok(Self {
            hwnd,
            compositor,
            target,
            clip,
            applied: (0, 0, 0.),
        })
    }
    pub unsafe fn sync(&mut self, owner: HWND, pos: POINT, [x, y, w, h]: [f32; 4], radius: f32) {
        let (width, height, r) = (
            w.round_ties_even() as i32 - 2,
            h.round_ties_even() as i32 - 2,
            radius.round_ties_even() - 1.,
        );
        let resized = self.applied != (width, height, r);
        if SetWindowPos(
            self.hwnd,
            owner,
            (pos.x as f32 + x).round_ties_even() as i32 + 1,
            (pos.y as f32 + y).round_ties_even() as i32 + 1,
            width,
            height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW | if resized { 0 } else { SWP_NOSIZE },
        ) != 0
            && resized
            && self
                .clip
                .SetSize(Vector2 {
                    X: width as f32,
                    Y: height as f32,
                })
                .is_ok()
            && self.clip.SetCornerRadius(Vector2 { X: r, Y: r }).is_ok()
        {
            self.applied = (width, height, r);
        }
    }
}
impl Drop for Glass {
    fn drop(&mut self) {
        let _ = self.target.Close();
        let _ = self.compositor.Close();
        unsafe {
            DestroyWindow(self.hwnd);
        }
    }
}

#[test]
#[ignore = "requires a Windows composition desktop"]
fn construct_hidden_backdrop() {
    unsafe {
        let glass = Glass::new(2.).expect("composition target");
        assert_eq!(IsWindowVisible(glass.hwnd), 0);
    }
}
