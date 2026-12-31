//! Composition-hosted WebView2 (`ICoreWebView2CompositionController`) on a
//! DirectComposition visual tree — the only hosting mode where a WebView can
//! composite with real per-pixel alpha, so the DWM material (Mica/acrylic) on
//! our top-level HWND shows through transparent page regions.
//!
//! `windows-webview` exposes only the HWND controller (which composites an
//! opaque redirection surface), so the composition interfaces are bound here
//! by hand in the crate's own generated style. Input has no child HWND: mouse
//! events are forwarded with `SendMouseInput`, and `MoveFocus` on
//! `WM_SETFOCUS` puts the WebView2 input site in charge of the keyboard.

#![allow(non_snake_case)]
#![allow(non_camel_case_types)]
#![allow(clippy::missing_transmute_annotations)]
#![allow(clippy::upper_case_acronyms)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use coredesk_platform::{HWND, POINT};
use windows::Win32::Foundation::HWND as DCompHwnd;
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows_core::{
    HRESULT, HSTRING, IUnknown, IUnknown_Vtbl, Interface, PCWSTR, PWSTR, Ref, Result, implement,
};

windows_core::link!("webview2loader.dll" "system" fn CreateCoreWebView2EnvironmentWithOptions(browserExecutableFolder: PCWSTR, userDataFolder: PCWSTR, environmentOptions: *mut core::ffi::c_void, environmentCreatedHandler: *mut core::ffi::c_void) -> HRESULT);
windows_core::link!("ole32.dll" "system" fn CoTaskMemAlloc(cb: usize) -> *mut core::ffi::c_void);
windows_core::link!("ole32.dll" "system" fn CoTaskMemFree(pv: *mut core::ffi::c_void));
windows_core::link!("user32.dll" "system" fn GetMessageW(msg: *mut MSG, hwnd: *mut core::ffi::c_void, min: u32, max: u32) -> i32);
windows_core::link!("user32.dll" "system" fn TranslateMessage(msg: *const MSG) -> i32);
windows_core::link!("user32.dll" "system" fn DispatchMessageW(msg: *const MSG) -> isize);

#[repr(C)]
#[derive(Default)]
struct MSG {
    hwnd: *mut core::ffi::c_void,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: u32,
    pt: POINT,
}

// ---------------------------------------------------------------------------
// Raw COM interfaces, vtable layouts copied slot-for-slot from WebView2.idl
// (SDK 1.0.2903.40). Every interface below is flattened: ancestor methods are
// repeated in declaration order; slots we never call stay `usize`.
// ---------------------------------------------------------------------------

type CF = *mut core::ffi::c_void;

/// The `windows` meta-crate's (windows-core 0.62) `Error` → our 0.100 `Error`:
/// both carry the same `HRESULT`, so only the shell differs.
fn w62(e: windows::core::Error) -> windows_core::Error {
    windows_core::Error::from_hresult(windows_core::HRESULT(e.code().0))
}

windows_core::imp::define_interface!(
    IWv2Environment,
    IWv2Environment_Vtbl,
    0xb96d755e_0319_4e92_a296_23436f46a1fc
);
windows_core::imp::interface_hierarchy!(IWv2Environment, windows_core::IUnknown);
#[repr(C)]
pub struct IWv2Environment_Vtbl {
    pub base__: IUnknown_Vtbl,
    CreateCoreWebView2Controller: usize,
    CreateWebResourceResponse: usize,
    BrowserVersionString: usize,
    add_NewBrowserVersionAvailable: usize,
    remove_NewBrowserVersionAvailable: usize,
}
impl windows_core::RuntimeName for IWv2Environment {}

windows_core::imp::define_interface!(
    IWv2Environment3,
    IWv2Environment3_Vtbl,
    0x80a22ae3_be7c_4ce2_afe1_5a50056cdeeb
);
windows_core::imp::interface_hierarchy!(IWv2Environment3, windows_core::IUnknown);
impl IWv2Environment3 {
    /// `ICoreWebView2Environment3::CreateCoreWebView2CompositionController`.
    pub unsafe fn CreateCoreWebView2CompositionController(
        &self,
        parent: CF,
        handler: *const IWv2CompControllerCompleted,
    ) -> Result<()> {
        unsafe {
            (Interface::vtable(self).CreateCoreWebView2CompositionController)(
                Interface::as_raw(self),
                parent,
                handler,
            )
            .ok()
        }
    }
}
#[repr(C)]
pub struct IWv2Environment3_Vtbl {
    pub base__: IUnknown_Vtbl,
    // ICoreWebView2Environment
    CreateCoreWebView2Controller: usize,
    CreateWebResourceResponse: usize,
    BrowserVersionString: usize,
    add_NewBrowserVersionAvailable: usize,
    remove_NewBrowserVersionAvailable: usize,
    // ICoreWebView2Environment2
    CreateWebResourceRequest: usize,
    // ICoreWebView2Environment3
    CreateCoreWebView2CompositionController:
        unsafe extern "system" fn(CF, CF, *const IWv2CompControllerCompleted) -> HRESULT,
    CreateCoreWebView2PointerInfo: usize,
}
impl windows_core::RuntimeName for IWv2Environment3 {}

windows_core::imp::define_interface!(
    IWv2CompositionController,
    IWv2CompositionController_Vtbl,
    0x3df9b733_b9ae_4a15_86b4_eb9ee9826469
);
windows_core::imp::interface_hierarchy!(IWv2CompositionController, windows_core::IUnknown);
impl IWv2CompositionController {
    pub unsafe fn put_RootVisualTarget(&self, target: CF) -> Result<()> {
        unsafe {
            (Interface::vtable(self).put_RootVisualTarget)(Interface::as_raw(self), target).ok()
        }
    }
    pub unsafe fn SendMouseInput(
        &self,
        kind: i32,
        virtual_keys: i32,
        mouse_data: u32,
        point: POINT,
    ) -> Result<()> {
        unsafe {
            (Interface::vtable(self).SendMouseInput)(
                Interface::as_raw(self),
                kind,
                virtual_keys,
                mouse_data,
                point,
            )
            .ok()
        }
    }
    pub unsafe fn Cursor(&self) -> Result<HCURSOR> {
        let mut cursor = std::ptr::null_mut();
        unsafe {
            (Interface::vtable(self).get_Cursor)(Interface::as_raw(self), &mut cursor).ok()?;
        }
        Ok(cursor)
    }
    pub unsafe fn SystemCursorId(&self) -> Result<u32> {
        let mut id = 0;
        unsafe {
            (Interface::vtable(self).get_SystemCursorId)(Interface::as_raw(self), &mut id).ok()?;
        }
        Ok(id)
    }
    pub unsafe fn add_CursorChanged(&self, handler: *const IWv2CursorChanged) -> Result<i64> {
        let mut token = 0;
        unsafe {
            (Interface::vtable(self).add_CursorChanged)(
                Interface::as_raw(self),
                handler,
                &mut token,
            )
            .ok()?;
        }
        Ok(token)
    }
}
pub type HCURSOR = *mut core::ffi::c_void;
#[repr(C)]
pub struct IWv2CompositionController_Vtbl {
    pub base__: IUnknown_Vtbl,
    get_RootVisualTarget: usize,
    put_RootVisualTarget: unsafe extern "system" fn(CF, CF) -> HRESULT,
    SendMouseInput: unsafe extern "system" fn(CF, i32, i32, u32, POINT) -> HRESULT,
    SendPointerInput: usize,
    get_Cursor: unsafe extern "system" fn(CF, *mut HCURSOR) -> HRESULT,
    get_SystemCursorId: unsafe extern "system" fn(CF, *mut u32) -> HRESULT,
    add_CursorChanged: unsafe extern "system" fn(CF, *const IWv2CursorChanged, *mut i64) -> HRESULT,
    remove_CursorChanged: usize,
}
impl windows_core::RuntimeName for IWv2CompositionController {}

windows_core::imp::define_interface!(
    IWv2Controller3,
    IWv2Controller3_Vtbl,
    0xf9614724_5d2b_41dc_aef7_73d62b51543b
);
windows_core::imp::interface_hierarchy!(IWv2Controller3, windows_core::IUnknown);
impl IWv2Controller3 {
    pub unsafe fn get_IsVisible(&self) -> Result<bool> {
        let mut v = 0i32;
        unsafe {
            (Interface::vtable(self).get_IsVisible)(Interface::as_raw(self), &mut v).ok()?;
        }
        Ok(v != 0)
    }
    pub unsafe fn put_IsVisible(&self, visible: bool) -> Result<()> {
        unsafe {
            (Interface::vtable(self).put_IsVisible)(Interface::as_raw(self), visible as i32).ok()
        }
    }
    pub unsafe fn put_Bounds(&self, bounds: RECT) -> Result<()> {
        unsafe { (Interface::vtable(self).put_Bounds)(Interface::as_raw(self), bounds).ok() }
    }
    pub unsafe fn MoveFocus(&self, reason: i32) -> Result<()> {
        unsafe { (Interface::vtable(self).MoveFocus)(Interface::as_raw(self), reason).ok() }
    }
    pub unsafe fn NotifyParentWindowPositionChanged(&self) -> Result<()> {
        unsafe {
            (Interface::vtable(self).NotifyParentWindowPositionChanged)(Interface::as_raw(self))
                .ok()
        }
    }
    pub unsafe fn Close(&self) -> Result<()> {
        unsafe { (Interface::vtable(self).Close)(Interface::as_raw(self)).ok() }
    }
    pub unsafe fn CoreWebView2(&self) -> Result<IWv2> {
        let mut webview = None;
        unsafe {
            (Interface::vtable(self).get_CoreWebView2)(Interface::as_raw(self), &mut webview)
                .ok()?;
        }
        webview.ok_or_else(windows_core::Error::empty)
    }
    pub unsafe fn put_DefaultBackgroundColor(&self, color: Wv2Color) -> Result<()> {
        unsafe {
            (Interface::vtable(self).put_DefaultBackgroundColor)(Interface::as_raw(self), color)
                .ok()
        }
    }
    pub unsafe fn put_RasterizationScale(&self, scale: f64) -> Result<()> {
        unsafe {
            (Interface::vtable(self).put_RasterizationScale)(Interface::as_raw(self), scale).ok()
        }
    }
    pub unsafe fn put_ShouldDetectMonitorScaleChanges(&self, detect: bool) -> Result<()> {
        unsafe {
            (Interface::vtable(self).put_ShouldDetectMonitorScaleChanges)(
                Interface::as_raw(self),
                detect as i32,
            )
            .ok()
        }
    }
    pub unsafe fn put_BoundsMode(&self, mode: i32) -> Result<()> {
        unsafe { (Interface::vtable(self).put_BoundsMode)(Interface::as_raw(self), mode).ok() }
    }
}
/// `COREWEBVIEW2_COLOR`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Wv2Color {
    pub a: u8,
    pub r: u8,
    pub g: u8,
    pub b: u8,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct RECT {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}
#[repr(C)]
pub struct IWv2Controller3_Vtbl {
    pub base__: IUnknown_Vtbl,
    // ICoreWebView2Controller
    get_IsVisible: unsafe extern "system" fn(CF, *mut i32) -> HRESULT,
    put_IsVisible: unsafe extern "system" fn(CF, i32) -> HRESULT,
    get_Bounds: usize,
    put_Bounds: unsafe extern "system" fn(CF, RECT) -> HRESULT,
    get_ZoomFactor: usize,
    put_ZoomFactor: usize,
    add_ZoomFactorChanged: usize,
    remove_ZoomFactorChanged: usize,
    SetBoundsAndZoomFactor: usize,
    MoveFocus: unsafe extern "system" fn(CF, i32) -> HRESULT,
    add_MoveFocusRequested: usize,
    remove_MoveFocusRequested: usize,
    add_GotFocus: usize,
    remove_GotFocus: usize,
    add_LostFocus: usize,
    remove_LostFocus: usize,
    add_AcceleratorKeyPressed: usize,
    remove_AcceleratorKeyPressed: usize,
    get_ParentWindow: usize,
    put_ParentWindow: usize,
    NotifyParentWindowPositionChanged: unsafe extern "system" fn(CF) -> HRESULT,
    Close: unsafe extern "system" fn(CF) -> HRESULT,
    get_CoreWebView2: unsafe extern "system" fn(CF, *mut Option<IWv2>) -> HRESULT,
    // ICoreWebView2Controller2
    get_DefaultBackgroundColor: usize,
    put_DefaultBackgroundColor: unsafe extern "system" fn(CF, Wv2Color) -> HRESULT,
    // ICoreWebView2Controller3
    get_RasterizationScale: usize,
    put_RasterizationScale: unsafe extern "system" fn(CF, f64) -> HRESULT,
    get_ShouldDetectMonitorScaleChanges: usize,
    put_ShouldDetectMonitorScaleChanges: unsafe extern "system" fn(CF, i32) -> HRESULT,
    add_RasterizationScaleChanged: usize,
    remove_RasterizationScaleChanged: usize,
    get_BoundsMode: usize,
    put_BoundsMode: unsafe extern "system" fn(CF, i32) -> HRESULT,
}
impl windows_core::RuntimeName for IWv2Controller3 {}

windows_core::imp::define_interface!(IWv2, IWv2_Vtbl, 0x76eceacb_0461_4d94_ac83_423a6793775e);
windows_core::imp::interface_hierarchy!(IWv2, windows_core::IUnknown);
impl IWv2 {
    pub unsafe fn Settings(&self) -> Result<IWv2Settings> {
        let mut settings = None;
        unsafe {
            (Interface::vtable(self).Settings)(Interface::as_raw(self), &mut settings).ok()?;
        }
        settings.ok_or_else(windows_core::Error::empty)
    }
    pub unsafe fn NavigateToString(&self, html: &HSTRING) -> Result<()> {
        unsafe {
            (Interface::vtable(self).NavigateToString)(
                Interface::as_raw(self),
                PCWSTR::from_raw(html.as_ptr()),
            )
            .ok()
        }
    }
    pub unsafe fn PostWebMessageAsJson(&self, json: &HSTRING) -> Result<()> {
        unsafe {
            (Interface::vtable(self).PostWebMessageAsJson)(
                Interface::as_raw(self),
                PCWSTR::from_raw(json.as_ptr()),
            )
            .ok()
        }
    }
    /// Registers a script that runs ahead of every future document's own
    /// scripts. The completion handler is null on purpose: the call is
    /// fire-and-forget before a navigation we control, and the runtime
    /// accepts a null handler (same as the SDK's C++ samples).
    pub unsafe fn AddScriptToExecuteOnDocumentCreated(&self, script: &HSTRING) -> Result<()> {
        unsafe {
            (Interface::vtable(self).AddScriptToExecuteOnDocumentCreated)(
                Interface::as_raw(self),
                PCWSTR::from_raw(script.as_ptr()),
                std::ptr::null_mut(),
            )
            .ok()
        }
    }
    /// `CapturePreview` as PNG (imageFormat 0) into `stream` — a raw
    /// IStream pointer the runtime writes; `handler` completes on the UI
    /// thread with the overall status.
    pub unsafe fn CapturePreview(
        &self,
        stream: CF,
        handler: *const IWv2CapturePreviewCompleted,
    ) -> Result<()> {
        unsafe {
            (Interface::vtable(self).CapturePreview)(
                Interface::as_raw(self),
                0, // COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG
                stream,
                handler,
            )
            .ok()
        }
    }
    pub unsafe fn add_WebMessageReceived(
        &self,
        handler: *const IWv2WebMessageReceived,
    ) -> Result<i64> {
        let mut token = 0;
        unsafe {
            (Interface::vtable(self).add_WebMessageReceived)(
                Interface::as_raw(self),
                handler,
                &mut token,
            )
            .ok()?;
        }
        Ok(token)
    }
    pub unsafe fn add_NavigationStarting(
        &self,
        handler: *const IWv2NavigationStarting,
    ) -> Result<i64> {
        let mut token = 0;
        unsafe {
            (Interface::vtable(self).add_NavigationStarting)(
                Interface::as_raw(self),
                handler,
                &mut token,
            )
            .ok()?;
        }
        Ok(token)
    }
    pub unsafe fn add_FrameNavigationStarting(
        &self,
        handler: *const IWv2NavigationStarting,
    ) -> Result<i64> {
        let mut token = 0;
        unsafe {
            (Interface::vtable(self).add_FrameNavigationStarting)(
                Interface::as_raw(self),
                handler,
                &mut token,
            )
            .ok()?;
        }
        Ok(token)
    }
    pub unsafe fn add_NewWindowRequested(
        &self,
        handler: *const IWv2NewWindowRequested,
    ) -> Result<i64> {
        let mut token = 0;
        unsafe {
            (Interface::vtable(self).add_NewWindowRequested)(
                Interface::as_raw(self),
                handler,
                &mut token,
            )
            .ok()?;
        }
        Ok(token)
    }
}
#[repr(C)]
pub struct IWv2_Vtbl {
    pub base__: IUnknown_Vtbl,
    Settings: unsafe extern "system" fn(CF, *mut Option<IWv2Settings>) -> HRESULT,
    Source: usize,
    Navigate: usize,
    NavigateToString: unsafe extern "system" fn(CF, PCWSTR) -> HRESULT,
    add_NavigationStarting:
        unsafe extern "system" fn(CF, *const IWv2NavigationStarting, *mut i64) -> HRESULT,
    remove_NavigationStarting: usize,
    add_ContentLoading: usize,
    remove_ContentLoading: usize,
    add_SourceChanged: usize,
    remove_SourceChanged: usize,
    add_HistoryChanged: usize,
    remove_HistoryChanged: usize,
    add_NavigationCompleted: usize,
    remove_NavigationCompleted: usize,
    add_FrameNavigationStarting:
        unsafe extern "system" fn(CF, *const IWv2NavigationStarting, *mut i64) -> HRESULT,
    remove_FrameNavigationStarting: usize,
    add_FrameNavigationCompleted: usize,
    remove_FrameNavigationCompleted: usize,
    add_ScriptDialogOpening: usize,
    remove_ScriptDialogOpening: usize,
    add_PermissionRequested: usize,
    remove_PermissionRequested: usize,
    add_ProcessFailed: usize,
    remove_ProcessFailed: usize,
    AddScriptToExecuteOnDocumentCreated: unsafe extern "system" fn(CF, PCWSTR, CF) -> HRESULT,
    RemoveScriptToExecuteOnDocumentCreated: usize,
    ExecuteScript: usize,
    CapturePreview:
        unsafe extern "system" fn(CF, i32, CF, *const IWv2CapturePreviewCompleted) -> HRESULT,
    Reload: usize,
    PostWebMessageAsJson: unsafe extern "system" fn(CF, PCWSTR) -> HRESULT,
    PostWebMessageAsString: usize,
    add_WebMessageReceived:
        unsafe extern "system" fn(CF, *const IWv2WebMessageReceived, *mut i64) -> HRESULT,
    remove_WebMessageReceived: usize,
    CallDevToolsProtocolMethod: usize,
    BrowserProcessId: usize,
    CanGoBack: usize,
    CanGoForward: usize,
    GoBack: usize,
    GoForward: usize,
    GetDevToolsProtocolEventReceiver: usize,
    Stop: usize,
    add_NewWindowRequested:
        unsafe extern "system" fn(CF, *const IWv2NewWindowRequested, *mut i64) -> HRESULT,
    remove_NewWindowRequested: usize,
    add_DocumentTitleChanged: usize,
    remove_DocumentTitleChanged: usize,
    DocumentTitle: usize,
    AddHostObjectToScript: usize,
    RemoveHostObjectFromScript: usize,
    OpenDevToolsWindow: usize,
    add_ContainsFullScreenElementChanged: usize,
    remove_ContainsFullScreenElementChanged: usize,
    ContainsFullScreenElement: usize,
    add_WebResourceRequested: usize,
    remove_WebResourceRequested: usize,
    AddWebResourceRequestedFilter: usize,
    RemoveWebResourceRequestedFilter: usize,
    add_WindowCloseRequested: usize,
    remove_WindowCloseRequested: usize,
}
impl windows_core::RuntimeName for IWv2 {}

windows_core::imp::define_interface!(
    IWv2Settings,
    IWv2Settings_Vtbl,
    0xe566e521_c5d0_4c92_9b17_5e7d028e0dbe
);
windows_core::imp::interface_hierarchy!(IWv2Settings, windows_core::IUnknown);
impl IWv2Settings {
    pub unsafe fn put_IsStatusBarEnabled(&self, enabled: bool) -> Result<()> {
        unsafe {
            (Interface::vtable(self).put_IsStatusBarEnabled)(
                Interface::as_raw(self),
                enabled as i32,
            )
            .ok()
        }
    }
    pub unsafe fn put_AreDefaultContextMenusEnabled(&self, enabled: bool) -> Result<()> {
        unsafe {
            (Interface::vtable(self).put_AreDefaultContextMenusEnabled)(
                Interface::as_raw(self),
                enabled as i32,
            )
            .ok()
        }
    }
    pub unsafe fn put_IsZoomControlEnabled(&self, enabled: bool) -> Result<()> {
        unsafe {
            (Interface::vtable(self).put_IsZoomControlEnabled)(
                Interface::as_raw(self),
                enabled as i32,
            )
            .ok()
        }
    }
    pub unsafe fn put_AreDevToolsEnabled(&self, enabled: bool) -> Result<()> {
        unsafe {
            (Interface::vtable(self).put_AreDevToolsEnabled)(
                Interface::as_raw(self),
                enabled as i32,
            )
            .ok()
        }
    }
    pub unsafe fn put_AreDefaultScriptDialogsEnabled(&self, enabled: bool) -> Result<()> {
        unsafe {
            (Interface::vtable(self).put_AreDefaultScriptDialogsEnabled)(
                Interface::as_raw(self),
                enabled as i32,
            )
            .ok()
        }
    }
    pub unsafe fn put_AreBrowserAcceleratorKeysEnabled(&self, enabled: bool) -> Result<()> {
        unsafe {
            (Interface::vtable(self).put_AreBrowserAcceleratorKeysEnabled)(
                Interface::as_raw(self),
                enabled as i32,
            )
            .ok()
        }
    }
}
#[repr(C)]
pub struct IWv2Settings_Vtbl {
    pub base__: IUnknown_Vtbl,
    get_IsScriptEnabled: usize,
    put_IsScriptEnabled: usize,
    get_IsWebMessageEnabled: usize,
    put_IsWebMessageEnabled: usize,
    get_AreDefaultScriptDialogsEnabled: usize,
    put_AreDefaultScriptDialogsEnabled: unsafe extern "system" fn(CF, i32) -> HRESULT,
    get_IsStatusBarEnabled: usize,
    put_IsStatusBarEnabled: unsafe extern "system" fn(CF, i32) -> HRESULT,
    get_AreDevToolsEnabled: usize,
    put_AreDevToolsEnabled: unsafe extern "system" fn(CF, i32) -> HRESULT,
    get_AreDefaultContextMenusEnabled: usize,
    put_AreDefaultContextMenusEnabled: unsafe extern "system" fn(CF, i32) -> HRESULT,
    get_AreHostObjectsAllowed: usize,
    put_AreHostObjectsAllowed: usize,
    get_IsZoomControlEnabled: usize,
    put_IsZoomControlEnabled: unsafe extern "system" fn(CF, i32) -> HRESULT,
    get_IsBuiltInErrorPageEnabled: usize,
    put_IsBuiltInErrorPageEnabled: usize,
    get_UserAgent: usize,
    put_UserAgent: usize,
    get_AreBrowserAcceleratorKeysEnabled: usize,
    put_AreBrowserAcceleratorKeysEnabled: unsafe extern "system" fn(CF, i32) -> HRESULT,
}
impl windows_core::RuntimeName for IWv2Settings {}

windows_core::imp::define_interface!(
    IWv2WebMessageReceivedEventArgs,
    IWv2WebMessageReceivedEventArgs_Vtbl,
    0x0f99a40c_e962_4207_9e92_e3d542eff849
);
windows_core::imp::interface_hierarchy!(IWv2WebMessageReceivedEventArgs, windows_core::IUnknown);
impl IWv2WebMessageReceivedEventArgs {
    /// JSON text of the posted message; freed with `CoTaskMemFree`.
    pub unsafe fn WebMessageAsJson(&self) -> Result<String> {
        let mut raw = PWSTR::null();
        unsafe {
            (Interface::vtable(self).get_WebMessageAsJson)(Interface::as_raw(self), &mut raw)
                .ok()?;
        }
        let text = if raw.is_null() {
            String::new()
        } else {
            unsafe { PCWSTR::from_raw(raw.0).to_string().unwrap_or_default() }
        };
        unsafe { CoTaskMemFree(raw.0.cast()) };
        Ok(text)
    }
}
#[repr(C)]
pub struct IWv2WebMessageReceivedEventArgs_Vtbl {
    pub base__: IUnknown_Vtbl,
    get_Source: usize,
    get_WebMessageAsJson: unsafe extern "system" fn(CF, *mut PWSTR) -> HRESULT,
    TryGetWebMessageAsString: usize,
}
impl windows_core::RuntimeName for IWv2WebMessageReceivedEventArgs {}

// ---------------------------------------------------------------------------
// ---------------------------------------------------------------------------
// Memory IStream — the sink `CapturePreview` writes PNG bytes into. The
// vtable is the flattened `ISequentialStream` + `IStream` layout (the wire
// shape since COM exists); `matches` answers both IIDs with the same object,
// which is the correct COM identity rule for a flattened implementation.
// Only Read/Write/Seek/SetSize/Stat carry logic — the encoder never touches
// the rest, which answers STG_E_INVALIDFUNCTION like any minimal stream.
// ---------------------------------------------------------------------------

const IID_ISEQUENTIAL_STREAM: windows_core::GUID =
    windows_core::GUID::from_u128(0x0c733a30_2a1c_11ce_ade5_00aa0044773d);
const STG_E_INVALIDFUNCTION_HR: HRESULT = HRESULT(-2147221247); // 0x80030001

windows_core::imp::define_interface!(
    IMemoryStream,
    IMemoryStream_Vtbl,
    0x0000000c_0000_0000_c000_000000000046 // IID_IStream
);
windows_core::imp::interface_hierarchy!(IMemoryStream, windows_core::IUnknown);
#[repr(C)]
pub struct IMemoryStream_Vtbl {
    pub base__: IUnknown_Vtbl,
    // ISequentialStream
    pub Read: unsafe extern "system" fn(CF, *mut u8, u32, *mut u32) -> HRESULT,
    pub Write: unsafe extern "system" fn(CF, *const u8, u32, *mut u32) -> HRESULT,
    // IStream
    pub Seek: unsafe extern "system" fn(CF, i64, u32, *mut u64) -> HRESULT,
    pub SetSize: unsafe extern "system" fn(CF, u64) -> HRESULT,
    pub CopyTo: unsafe extern "system" fn(CF, CF, u64, *mut u64, *mut u64) -> HRESULT,
    pub Commit: unsafe extern "system" fn(CF, u32) -> HRESULT,
    pub Revert: unsafe extern "system" fn(CF) -> HRESULT,
    pub LockRegion: unsafe extern "system" fn(CF, u64, u64, u32) -> HRESULT,
    pub UnlockRegion: unsafe extern "system" fn(CF, u64, u64, u32) -> HRESULT,
    pub Stat: unsafe extern "system" fn(CF, *mut MemoryStatStg, u32) -> HRESULT,
    pub Clone: unsafe extern "system" fn(CF, *mut CF) -> HRESULT,
}
/// STATSTG as a consumer reads it back — only `cb_size`/`stype` carry meaning
/// for an anonymous memory stream; the rest stays zeroed.
#[repr(C)]
#[derive(Default)]
pub struct MemoryStatStg {
    pwcs_name: CF,
    stype: u32,
    cb_size: u64,
    mtime: u64,
    ctime: u64,
    atime: u64,
    grf_mode: u32,
    grf_locks: u32,
    clsid: windows_core::GUID,
    grf_state_bits: u32,
    reserved: u32,
}
pub trait IMemoryStream_Impl: windows_core::IUnknownImpl {
    fn Read(&self, pv: *mut u8, cb: u32, read: *mut u32) -> Result<()>;
    fn Write(&self, pv: *const u8, cb: u32, written: *mut u32) -> Result<()>;
    fn Seek(&self, move_: i64, origin: u32, new_position: *mut u64) -> Result<()>;
    fn SetSize(&self, size: u64) -> Result<()>;
    fn Commit(&self, flags: u32) -> Result<()>;
    fn Revert(&self) -> Result<()>;
    fn Stat(&self, stat: *mut MemoryStatStg, flags: u32) -> Result<()>;
}
impl IMemoryStream_Vtbl {
    pub const fn new<Identity: IMemoryStream_Impl, const OFFSET: isize>() -> Self {
        unsafe extern "system" fn Read<Identity: IMemoryStream_Impl, const OFFSET: isize>(
            this: CF,
            pv: *mut u8,
            cb: u32,
            read: *mut u32,
        ) -> HRESULT {
            unsafe {
                let this: &Identity =
                    &*((this as *const *const ()).offset(OFFSET) as *const Identity);
                IMemoryStream_Impl::Read(this, pv, cb, read).into()
            }
        }
        unsafe extern "system" fn Write<Identity: IMemoryStream_Impl, const OFFSET: isize>(
            this: CF,
            pv: *const u8,
            cb: u32,
            written: *mut u32,
        ) -> HRESULT {
            unsafe {
                let this: &Identity =
                    &*((this as *const *const ()).offset(OFFSET) as *const Identity);
                IMemoryStream_Impl::Write(this, pv, cb, written).into()
            }
        }
        unsafe extern "system" fn Seek<Identity: IMemoryStream_Impl, const OFFSET: isize>(
            this: CF,
            move_: i64,
            origin: u32,
            new_position: *mut u64,
        ) -> HRESULT {
            unsafe {
                let this: &Identity =
                    &*((this as *const *const ()).offset(OFFSET) as *const Identity);
                IMemoryStream_Impl::Seek(this, move_, origin, new_position).into()
            }
        }
        unsafe extern "system" fn SetSize<Identity: IMemoryStream_Impl, const OFFSET: isize>(
            this: CF,
            size: u64,
        ) -> HRESULT {
            unsafe {
                let this: &Identity =
                    &*((this as *const *const ()).offset(OFFSET) as *const Identity);
                IMemoryStream_Impl::SetSize(this, size).into()
            }
        }
        unsafe extern "system" fn Commit<Identity: IMemoryStream_Impl, const OFFSET: isize>(
            this: CF,
            flags: u32,
        ) -> HRESULT {
            unsafe {
                let this: &Identity =
                    &*((this as *const *const ()).offset(OFFSET) as *const Identity);
                IMemoryStream_Impl::Commit(this, flags).into()
            }
        }
        unsafe extern "system" fn Revert<Identity: IMemoryStream_Impl, const OFFSET: isize>(
            this: CF,
        ) -> HRESULT {
            unsafe {
                let this: &Identity =
                    &*((this as *const *const ()).offset(OFFSET) as *const Identity);
                IMemoryStream_Impl::Revert(this).into()
            }
        }
        unsafe extern "system" fn Stat<Identity: IMemoryStream_Impl, const OFFSET: isize>(
            this: CF,
            stat: *mut MemoryStatStg,
            flags: u32,
        ) -> HRESULT {
            unsafe {
                let this: &Identity =
                    &*((this as *const *const ()).offset(OFFSET) as *const Identity);
                IMemoryStream_Impl::Stat(this, stat, flags).into()
            }
        }
        unsafe extern "system" fn copyto_stub<Identity: IMemoryStream_Impl, const OFFSET: isize>(
            _this: CF,
            _stream: CF,
            _cb: u64,
            _read: *mut u64,
            _written: *mut u64,
        ) -> HRESULT {
            let _ = core::marker::PhantomData::<Identity>;
            STG_E_INVALIDFUNCTION_HR
        }
        unsafe extern "system" fn lock_stub<Identity: IMemoryStream_Impl, const OFFSET: isize>(
            _this: CF,
            _offset: u64,
            _len: u64,
            _type: u32,
        ) -> HRESULT {
            let _ = core::marker::PhantomData::<Identity>;
            STG_E_INVALIDFUNCTION_HR
        }
        unsafe extern "system" fn clone_stub<Identity: IMemoryStream_Impl, const OFFSET: isize>(
            _this: CF,
            _out: *mut CF,
        ) -> HRESULT {
            let _ = core::marker::PhantomData::<Identity>;
            STG_E_INVALIDFUNCTION_HR
        }
        Self {
            base__: IUnknown_Vtbl::new::<Identity, OFFSET>(),
            Read: Read::<Identity, OFFSET>,
            Write: Write::<Identity, OFFSET>,
            Seek: Seek::<Identity, OFFSET>,
            SetSize: SetSize::<Identity, OFFSET>,
            CopyTo: copyto_stub::<Identity, OFFSET>,
            Commit: Commit::<Identity, OFFSET>,
            Revert: Revert::<Identity, OFFSET>,
            LockRegion: lock_stub::<Identity, OFFSET>,
            UnlockRegion: lock_stub::<Identity, OFFSET>,
            Stat: Stat::<Identity, OFFSET>,
            Clone: clone_stub::<Identity, OFFSET>,
        }
    }
    pub fn matches(iid: &windows_core::GUID) -> bool {
        iid == &<IMemoryStream as Interface>::IID || iid == &IID_ISEQUENTIAL_STREAM
    }
}
impl windows_core::RuntimeName for IMemoryStream {}

/// Growable in-memory sink. The write position is a cursor like a file's:
/// writes land at it and pull the length along, seeks move it. The shared
/// buffer handle lets the completion path read the bytes back without
/// touching the COM object again.
#[implement(IMemoryStream)]
struct MemoryStream {
    buf: Rc<RefCell<Vec<u8>>>,
    pos: Cell<u64>,
}

impl MemoryStream {
    fn new() -> (Self, Rc<RefCell<Vec<u8>>>) {
        let buf = Rc::new(RefCell::new(Vec::new()));
        (
            Self {
                buf: buf.clone(),
                pos: Cell::new(0),
            },
            buf,
        )
    }
}

impl IMemoryStream_Impl for MemoryStream_Impl {
    fn Read(&self, pv: *mut u8, cb: u32, read: *mut u32) -> Result<()> {
        let buf = self.buf.borrow();
        let pos = self.pos.get().min(buf.len() as u64) as usize;
        let avail = &buf[pos..];
        let n = avail.len().min(cb as usize);
        if !pv.is_null() && n > 0 {
            unsafe { std::ptr::copy_nonoverlapping(avail.as_ptr(), pv, n) };
        }
        self.pos.set(pos as u64 + n as u64);
        if !read.is_null() {
            unsafe { *read = n as u32 };
        }
        Ok(())
    }
    fn Write(&self, pv: *const u8, cb: u32, written: *mut u32) -> Result<()> {
        if pv.is_null() && cb > 0 {
            return Err(windows_core::Error::from_hresult(HRESULT(-2147024809))); // E_INVALIDARG
        }
        let mut buf = self.buf.borrow_mut();
        let pos = self.pos.get().min(usize::MAX as u64) as usize;
        let end = pos.saturating_add(cb as usize);
        if end > buf.len() {
            buf.resize(end, 0);
        }
        if cb > 0 {
            unsafe { std::ptr::copy_nonoverlapping(pv, buf[pos..end].as_mut_ptr(), cb as usize) };
        }
        self.pos.set(end as u64);
        if !written.is_null() {
            unsafe { *written = cb };
        }
        Ok(())
    }
    fn Seek(&self, move_: i64, origin: u32, new_position: *mut u64) -> Result<()> {
        let len = self.buf.borrow().len() as i64;
        let cur = self.pos.get() as i64;
        let base = match origin {
            0 => 0,   // STREAM_SEEK_SET
            1 => cur, // STREAM_SEEK_CUR
            2 => len, // STREAM_SEEK_END
            _ => return Err(windows_core::Error::from_hresult(HRESULT(-2147024809))),
        };
        let next = base.saturating_add(move_);
        if next < 0 {
            return Err(windows_core::Error::from_hresult(STG_E_INVALIDFUNCTION_HR));
        }
        self.pos.set(next as u64);
        if !new_position.is_null() {
            unsafe { *new_position = next as u64 };
        }
        Ok(())
    }
    fn SetSize(&self, size: u64) -> Result<()> {
        self.buf
            .borrow_mut()
            .resize(size.min(usize::MAX as u64) as usize, 0);
        if self.pos.get() > size {
            self.pos.set(size);
        }
        Ok(())
    }
    fn Commit(&self, _flags: u32) -> Result<()> {
        Ok(())
    }
    fn Revert(&self) -> Result<()> {
        Ok(())
    }
    fn Stat(&self, stat: *mut MemoryStatStg, _flags: u32) -> Result<()> {
        if stat.is_null() {
            return Err(windows_core::Error::from_hresult(STG_E_INVALIDFUNCTION_HR));
        }
        let len = self.buf.borrow().len() as u64;
        unsafe {
            *stat = MemoryStatStg {
                stype: 2, // STGTY_STREAM
                cb_size: len,
                ..Default::default()
            }
        };
        Ok(())
    }
}

// Handler interfaces (implemented by us through `implement`).
// ---------------------------------------------------------------------------

windows_core::imp::define_interface!(
    IWv2CompControllerCompleted,
    IWv2CompControllerCompleted_Vtbl,
    0x02fab84b_1428_4fb7_ad45_1b2e64736184
);
windows_core::imp::interface_hierarchy!(IWv2CompControllerCompleted, windows_core::IUnknown);
#[repr(C)]
pub struct IWv2CompControllerCompleted_Vtbl {
    pub base__: IUnknown_Vtbl,
    pub Invoke: unsafe extern "system" fn(CF, HRESULT, CF) -> HRESULT,
}
pub trait IWv2CompControllerCompleted_Impl: windows_core::IUnknownImpl {
    fn Invoke(&self, errorcode: HRESULT, result: Ref<IWv2CompositionController>) -> Result<()>;
}
impl IWv2CompControllerCompleted_Vtbl {
    pub const fn new<Identity: IWv2CompControllerCompleted_Impl, const OFFSET: isize>() -> Self {
        unsafe extern "system" fn Invoke<
            Identity: IWv2CompControllerCompleted_Impl,
            const OFFSET: isize,
        >(
            this: CF,
            errorcode: HRESULT,
            result: CF,
        ) -> HRESULT {
            unsafe {
                let this: &Identity =
                    &*((this as *const *const ()).offset(OFFSET) as *const Identity);
                IWv2CompControllerCompleted_Impl::Invoke(
                    this,
                    errorcode,
                    core::mem::transmute_copy(&result),
                )
                .into()
            }
        }
        Self {
            base__: IUnknown_Vtbl::new::<Identity, OFFSET>(),
            Invoke: Invoke::<Identity, OFFSET>,
        }
    }
    pub fn matches(iid: &windows_core::GUID) -> bool {
        iid == &<IWv2CompControllerCompleted as Interface>::IID
    }
}
impl windows_core::RuntimeName for IWv2CompControllerCompleted {}

windows_core::imp::define_interface!(
    IWv2CapturePreviewCompleted,
    IWv2CapturePreviewCompleted_Vtbl,
    0x697e05e9_3d8f_45fa_96f4_8ffe1ededaf5
);
windows_core::imp::interface_hierarchy!(IWv2CapturePreviewCompleted, windows_core::IUnknown);
#[repr(C)]
pub struct IWv2CapturePreviewCompleted_Vtbl {
    pub base__: IUnknown_Vtbl,
    pub Invoke: unsafe extern "system" fn(CF, HRESULT) -> HRESULT,
}
pub trait IWv2CapturePreviewCompleted_Impl: windows_core::IUnknownImpl {
    fn Invoke(&self, errorcode: HRESULT) -> Result<()>;
}
impl IWv2CapturePreviewCompleted_Vtbl {
    pub const fn new<Identity: IWv2CapturePreviewCompleted_Impl, const OFFSET: isize>() -> Self {
        unsafe extern "system" fn Invoke<
            Identity: IWv2CapturePreviewCompleted_Impl,
            const OFFSET: isize,
        >(
            this: CF,
            errorcode: HRESULT,
        ) -> HRESULT {
            unsafe {
                let this: &Identity =
                    &*((this as *const *const ()).offset(OFFSET) as *const Identity);
                IWv2CapturePreviewCompleted_Impl::Invoke(this, errorcode).into()
            }
        }
        Self {
            base__: IUnknown_Vtbl::new::<Identity, OFFSET>(),
            Invoke: Invoke::<Identity, OFFSET>,
        }
    }
    pub fn matches(iid: &windows_core::GUID) -> bool {
        iid == &<IWv2CapturePreviewCompleted as Interface>::IID
    }
}
impl windows_core::RuntimeName for IWv2CapturePreviewCompleted {}

windows_core::imp::define_interface!(
    IWv2CursorChanged,
    IWv2CursorChanged_Vtbl,
    0x9da43ccc_26e1_4dad_b56c_d8961c94c571
);
windows_core::imp::interface_hierarchy!(IWv2CursorChanged, windows_core::IUnknown);
#[repr(C)]
pub struct IWv2CursorChanged_Vtbl {
    pub base__: IUnknown_Vtbl,
    pub Invoke: unsafe extern "system" fn(CF, CF, CF) -> HRESULT,
}
pub trait IWv2CursorChanged_Impl: windows_core::IUnknownImpl {
    fn Invoke(&self, sender: Ref<IWv2CompositionController>, args: Ref<IUnknown>) -> Result<()>;
}
impl IWv2CursorChanged_Vtbl {
    pub const fn new<Identity: IWv2CursorChanged_Impl, const OFFSET: isize>() -> Self {
        unsafe extern "system" fn Invoke<Identity: IWv2CursorChanged_Impl, const OFFSET: isize>(
            this: CF,
            sender: CF,
            args: CF,
        ) -> HRESULT {
            unsafe {
                let this: &Identity =
                    &*((this as *const *const ()).offset(OFFSET) as *const Identity);
                IWv2CursorChanged_Impl::Invoke(
                    this,
                    core::mem::transmute_copy(&sender),
                    core::mem::transmute_copy(&args),
                )
                .into()
            }
        }
        Self {
            base__: IUnknown_Vtbl::new::<Identity, OFFSET>(),
            Invoke: Invoke::<Identity, OFFSET>,
        }
    }
    pub fn matches(iid: &windows_core::GUID) -> bool {
        iid == &<IWv2CursorChanged as Interface>::IID
    }
}
impl windows_core::RuntimeName for IWv2CursorChanged {}

windows_core::imp::define_interface!(
    IWv2WebMessageReceived,
    IWv2WebMessageReceived_Vtbl,
    0x57213f19_00e6_49fa_8e07_898ea01ecbd2
);
windows_core::imp::interface_hierarchy!(IWv2WebMessageReceived, windows_core::IUnknown);
#[repr(C)]
pub struct IWv2WebMessageReceived_Vtbl {
    pub base__: IUnknown_Vtbl,
    pub Invoke: unsafe extern "system" fn(CF, CF, CF) -> HRESULT,
}
pub trait IWv2WebMessageReceived_Impl: windows_core::IUnknownImpl {
    fn Invoke(&self, sender: Ref<IWv2>, args: Ref<IWv2WebMessageReceivedEventArgs>) -> Result<()>;
}
impl IWv2WebMessageReceived_Vtbl {
    pub const fn new<Identity: IWv2WebMessageReceived_Impl, const OFFSET: isize>() -> Self {
        unsafe extern "system" fn Invoke<
            Identity: IWv2WebMessageReceived_Impl,
            const OFFSET: isize,
        >(
            this: CF,
            sender: CF,
            args: CF,
        ) -> HRESULT {
            unsafe {
                let this: &Identity =
                    &*((this as *const *const ()).offset(OFFSET) as *const Identity);
                IWv2WebMessageReceived_Impl::Invoke(
                    this,
                    core::mem::transmute_copy(&sender),
                    core::mem::transmute_copy(&args),
                )
                .into()
            }
        }
        Self {
            base__: IUnknown_Vtbl::new::<Identity, OFFSET>(),
            Invoke: Invoke::<Identity, OFFSET>,
        }
    }
    pub fn matches(iid: &windows_core::GUID) -> bool {
        iid == &<IWv2WebMessageReceived as Interface>::IID
    }
}
impl windows_core::RuntimeName for IWv2WebMessageReceived {}

windows_core::imp::define_interface!(
    IWv2NavigationStartingEventArgs,
    IWv2NavigationStartingEventArgs_Vtbl,
    0x5b495469_e119_438a_9b18_7604f25f2e49
);
windows_core::imp::interface_hierarchy!(IWv2NavigationStartingEventArgs, windows_core::IUnknown);
impl IWv2NavigationStartingEventArgs {
    /// Navigation target URI; freed with `CoTaskMemFree`.
    unsafe fn uri(&self) -> Result<String> {
        let mut raw = PWSTR::null();
        unsafe {
            (Interface::vtable(self).get_Uri)(Interface::as_raw(self), &mut raw).ok()?;
        }
        let text = if raw.is_null() {
            String::new()
        } else {
            unsafe { PCWSTR::from_raw(raw.0).to_string().unwrap_or_default() }
        };
        unsafe { CoTaskMemFree(raw.0.cast()) };
        Ok(text)
    }
    unsafe fn put_cancel(&self, cancel: bool) -> Result<()> {
        unsafe { (Interface::vtable(self).put_Cancel)(Interface::as_raw(self), cancel as i32).ok() }
    }
}
#[repr(C)]
pub struct IWv2NavigationStartingEventArgs_Vtbl {
    pub base__: IUnknown_Vtbl,
    get_Uri: unsafe extern "system" fn(CF, *mut PWSTR) -> HRESULT,
    get_IsUserInitiated: usize,
    get_IsRedirected: usize,
    get_NavigationId: usize,
    get_Cancel: usize,
    put_Cancel: unsafe extern "system" fn(CF, i32) -> HRESULT,
}
impl windows_core::RuntimeName for IWv2NavigationStartingEventArgs {}

windows_core::imp::define_interface!(
    IWv2NavigationStarting,
    IWv2NavigationStarting_Vtbl,
    0x9adbe429_f36d_432b_9ddc_f8881fbd76e3
);
windows_core::imp::interface_hierarchy!(IWv2NavigationStarting, windows_core::IUnknown);
#[repr(C)]
pub struct IWv2NavigationStarting_Vtbl {
    pub base__: IUnknown_Vtbl,
    pub Invoke: unsafe extern "system" fn(CF, CF, CF) -> HRESULT,
}
pub trait IWv2NavigationStarting_Impl: windows_core::IUnknownImpl {
    fn Invoke(&self, sender: Ref<IWv2>, args: Ref<IWv2NavigationStartingEventArgs>) -> Result<()>;
}
impl IWv2NavigationStarting_Vtbl {
    pub const fn new<Identity: IWv2NavigationStarting_Impl, const OFFSET: isize>() -> Self {
        unsafe extern "system" fn Invoke<
            Identity: IWv2NavigationStarting_Impl,
            const OFFSET: isize,
        >(
            this: CF,
            sender: CF,
            args: CF,
        ) -> HRESULT {
            unsafe {
                let this: &Identity =
                    &*((this as *const *const ()).offset(OFFSET) as *const Identity);
                IWv2NavigationStarting_Impl::Invoke(
                    this,
                    core::mem::transmute_copy(&sender),
                    core::mem::transmute_copy(&args),
                )
                .into()
            }
        }
        Self {
            base__: IUnknown_Vtbl::new::<Identity, OFFSET>(),
            Invoke: Invoke::<Identity, OFFSET>,
        }
    }
    pub fn matches(iid: &windows_core::GUID) -> bool {
        iid == &<IWv2NavigationStarting as Interface>::IID
    }
}
impl windows_core::RuntimeName for IWv2NavigationStarting {}

windows_core::imp::define_interface!(
    IWv2NewWindowRequestedEventArgs,
    IWv2NewWindowRequestedEventArgs_Vtbl,
    0x34acb11c_fc37_4418_9132_f9c21d1eafb9
);
windows_core::imp::interface_hierarchy!(IWv2NewWindowRequestedEventArgs, windows_core::IUnknown);
impl IWv2NewWindowRequestedEventArgs {
    /// Suppress the popup — the page's `window.open`/`target=_blank`
    /// request dies handled, nothing is spawned.
    unsafe fn put_handled(&self, handled: bool) -> Result<()> {
        unsafe {
            (Interface::vtable(self).put_Handled)(Interface::as_raw(self), handled as i32).ok()
        }
    }
}
#[repr(C)]
pub struct IWv2NewWindowRequestedEventArgs_Vtbl {
    pub base__: IUnknown_Vtbl,
    get_Uri: usize,
    get_NewWindow: usize,
    put_NewWindow: usize,
    get_Handled: usize,
    put_Handled: unsafe extern "system" fn(CF, i32) -> HRESULT,
    get_IsUserInitiated: usize,
    get_WindowFeatures: usize,
    get_Deferral: usize,
}
impl windows_core::RuntimeName for IWv2NewWindowRequestedEventArgs {}

windows_core::imp::define_interface!(
    IWv2NewWindowRequested,
    IWv2NewWindowRequested_Vtbl,
    0xd4c185fe_c81c_4989_97af_2d3fa7ab5651
);
windows_core::imp::interface_hierarchy!(IWv2NewWindowRequested, windows_core::IUnknown);
#[repr(C)]
pub struct IWv2NewWindowRequested_Vtbl {
    pub base__: IUnknown_Vtbl,
    pub Invoke: unsafe extern "system" fn(CF, CF, CF) -> HRESULT,
}
pub trait IWv2NewWindowRequested_Impl: windows_core::IUnknownImpl {
    fn Invoke(&self, sender: Ref<IWv2>, args: Ref<IWv2NewWindowRequestedEventArgs>) -> Result<()>;
}
impl IWv2NewWindowRequested_Vtbl {
    pub const fn new<Identity: IWv2NewWindowRequested_Impl, const OFFSET: isize>() -> Self {
        unsafe extern "system" fn Invoke<
            Identity: IWv2NewWindowRequested_Impl,
            const OFFSET: isize,
        >(
            this: CF,
            sender: CF,
            args: CF,
        ) -> HRESULT {
            unsafe {
                let this: &Identity =
                    &*((this as *const *const ()).offset(OFFSET) as *const Identity);
                IWv2NewWindowRequested_Impl::Invoke(
                    this,
                    core::mem::transmute_copy(&sender),
                    core::mem::transmute_copy(&args),
                )
                .into()
            }
        }
        Self {
            base__: IUnknown_Vtbl::new::<Identity, OFFSET>(),
            Invoke: Invoke::<Identity, OFFSET>,
        }
    }
    pub fn matches(iid: &windows_core::GUID) -> bool {
        iid == &<IWv2NewWindowRequested as Interface>::IID
    }
}
impl windows_core::RuntimeName for IWv2NewWindowRequested {}

windows_core::imp::define_interface!(
    IWv2EnvCompleted,
    IWv2EnvCompleted_Vtbl,
    0x4a5c436e_a9e3_4a2e_89c3_910d3513f5cc
);
windows_core::imp::interface_hierarchy!(IWv2EnvCompleted, windows_core::IUnknown);
#[repr(C)]
pub struct IWv2EnvCompleted_Vtbl {
    pub base__: IUnknown_Vtbl,
    pub Invoke: unsafe extern "system" fn(CF, HRESULT, CF) -> HRESULT,
}
pub trait IWv2EnvCompleted_Impl: windows_core::IUnknownImpl {
    fn Invoke(&self, errorcode: HRESULT, result: Ref<IWv2Environment>) -> Result<()>;
}
impl IWv2EnvCompleted_Vtbl {
    pub const fn new<Identity: IWv2EnvCompleted_Impl, const OFFSET: isize>() -> Self {
        unsafe extern "system" fn Invoke<Identity: IWv2EnvCompleted_Impl, const OFFSET: isize>(
            this: CF,
            errorcode: HRESULT,
            result: CF,
        ) -> HRESULT {
            unsafe {
                let this: &Identity =
                    &*((this as *const *const ()).offset(OFFSET) as *const Identity);
                IWv2EnvCompleted_Impl::Invoke(this, errorcode, core::mem::transmute_copy(&result))
                    .into()
            }
        }
        Self {
            base__: IUnknown_Vtbl::new::<Identity, OFFSET>(),
            Invoke: Invoke::<Identity, OFFSET>,
        }
    }
    pub fn matches(iid: &windows_core::GUID) -> bool {
        iid == &<IWv2EnvCompleted as Interface>::IID
    }
}
impl windows_core::RuntimeName for IWv2EnvCompleted {}

// ---------------------------------------------------------------------------
// Handler implementations.
// ---------------------------------------------------------------------------

/// Stores the async result so the nested pump can return it.
type Slot<T> = Rc<Cell<Option<Result<T>>>>;

fn slot<T>() -> Slot<T> {
    Rc::new(Cell::new(None))
}

/// WebView2 completes handlers by posting to this thread's queue: pump until
/// the slot is filled. Mirrors windows-webview's own `pump::wait`.
fn pump<T>(slot: &Slot<T>) -> Result<T> {
    let mut message = MSG::default();
    loop {
        if let Some(value) = slot.take() {
            return value;
        }
        unsafe {
            match GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) {
                -1 => return Err(windows_core::Error::from_thread()),
                0 => return Err(windows_core::Error::empty()),
                _ => {
                    let _ = TranslateMessage(&message);
                    let _ = DispatchMessageW(&message);
                }
            }
        }
    }
}

#[implement(IWv2EnvCompleted)]
struct EnvCompleted(Cell<Option<Box<dyn FnOnce(Result<IWv2Environment>)>>>);

impl IWv2EnvCompleted_Impl for EnvCompleted_Impl {
    fn Invoke(&self, errorcode: HRESULT, result: Ref<IWv2Environment>) -> Result<()> {
        let outcome = errorcode.ok().and_then(|()| result.ok().cloned());
        if let Some(handler) = self.0.take() {
            handler(outcome);
        }
        Ok(())
    }
}

#[implement(IWv2CompControllerCompleted)]
struct CompCompleted(Cell<Option<Box<dyn FnOnce(Result<IWv2CompositionController>)>>>);

impl IWv2CompControllerCompleted_Impl for CompCompleted_Impl {
    fn Invoke(&self, errorcode: HRESULT, result: Ref<IWv2CompositionController>) -> Result<()> {
        let outcome = errorcode.ok().and_then(|()| result.ok().cloned());
        if let Some(handler) = self.0.take() {
            handler(outcome);
        }
        Ok(())
    }
}

#[implement(IWv2CursorChanged)]
struct CursorChanged(Rc<RefCell<dyn FnMut(&IWv2CompositionController)>>);

impl IWv2CursorChanged_Impl for CursorChanged_Impl {
    fn Invoke(&self, sender: Ref<IWv2CompositionController>, _args: Ref<IUnknown>) -> Result<()> {
        if let Ok(sender) = sender.ok() {
            (self.0.borrow_mut())(sender);
        }
        Ok(())
    }
}

#[implement(IWv2CapturePreviewCompleted)]
struct CapturePreviewCompleted(Cell<Option<Box<dyn FnOnce(Result<()>)>>>);

impl IWv2CapturePreviewCompleted_Impl for CapturePreviewCompleted_Impl {
    fn Invoke(&self, errorcode: HRESULT) -> Result<()> {
        if let Some(handler) = self.0.take() {
            handler(errorcode.ok());
        }
        Ok(())
    }
}

#[implement(IWv2WebMessageReceived)]
struct WebMessageReceived(Rc<dyn Fn(String)>);

impl IWv2WebMessageReceived_Impl for WebMessageReceived_Impl {
    fn Invoke(&self, _sender: Ref<IWv2>, args: Ref<IWv2WebMessageReceivedEventArgs>) -> Result<()> {
        if let Ok(args) = args.ok()
            && let Ok(json) = unsafe { args.WebMessageAsJson() }
        {
            (self.0)(json);
        }
        Ok(())
    }
}

/// Navigation gate: every hosted page is a `NavigateToString`'d local
/// document. `NavigateToString` doesn't report `about:blank` as its URI,
/// so a URI allowlist can't tell our loads from page-initiated hops —
/// count instead: each `navigate_to_string` mints one token the next
/// NavigationStarting consumes, and anything beyond those (injected
/// links, `location.href`) is cancelled. The control's implicit
/// `about:blank` navigation is always allowed. Sandboxed `about:srcdoc`
/// frames are allowed only on the frame handler for the clock picker preview;
/// the embedded widget CSP blocks frames nested inside the preview.
#[implement(IWv2NavigationStarting)]
struct NavigationStarting {
    minted: Rc<Cell<usize>>,
    allow_srcdoc: bool,
}

impl IWv2NavigationStarting_Impl for NavigationStarting_Impl {
    fn Invoke(&self, _sender: Ref<IWv2>, args: Ref<IWv2NavigationStartingEventArgs>) -> Result<()> {
        if let Ok(args) = args.ok() {
            let minted = self.minted.get() > 0;
            if minted {
                self.minted.set(self.minted.get() - 1);
            } else {
                let uri = unsafe { args.uri() }.unwrap_or_default();
                let allowed_about = uri.is_empty()
                    || uri.eq_ignore_ascii_case("about:blank")
                    || (self.allow_srcdoc && uri.eq_ignore_ascii_case("about:srcdoc"));
                if !allowed_about {
                    let _ = unsafe { args.put_cancel(true) };
                }
            }
        }
        Ok(())
    }
}

/// Popup gate: `window.open`/`target=_blank` from a hosted widget page
/// is always suppressed.
#[implement(IWv2NewWindowRequested)]
struct NewWindowRequested;

impl IWv2NewWindowRequested_Impl for NewWindowRequested_Impl {
    fn Invoke(&self, _sender: Ref<IWv2>, args: Ref<IWv2NewWindowRequestedEventArgs>) -> Result<()> {
        if let Ok(args) = args.ok() {
            let _ = unsafe { args.put_handled(true) };
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// The composition environment + hosted WebView pair.
// ---------------------------------------------------------------------------

// `ICoreWebView2EnvironmentOptions`, implemented by the caller and handed to
// `CreateCoreWebView2EnvironmentWithOptions`. Only the base interface is
// offered — the loader QIs for the newer option interfaces and skips them.
windows_core::imp::define_interface!(
    IWv2EnvironmentOptions,
    IWv2EnvironmentOptions_Vtbl,
    0x2fde08a8_1e9a_4766_8c05_95a9ceb9d1c5
);
windows_core::imp::interface_hierarchy!(IWv2EnvironmentOptions, windows_core::IUnknown);
#[repr(C)]
pub struct IWv2EnvironmentOptions_Vtbl {
    pub base__: IUnknown_Vtbl,
    get_AdditionalBrowserArguments: unsafe extern "system" fn(CF, *mut PWSTR) -> HRESULT,
    put_AdditionalBrowserArguments: unsafe extern "system" fn(CF, PCWSTR) -> HRESULT,
    get_Language: unsafe extern "system" fn(CF, *mut PWSTR) -> HRESULT,
    put_Language: unsafe extern "system" fn(CF, PCWSTR) -> HRESULT,
    get_TargetCompatibleBrowserVersion: unsafe extern "system" fn(CF, *mut PWSTR) -> HRESULT,
    put_TargetCompatibleBrowserVersion: unsafe extern "system" fn(CF, PCWSTR) -> HRESULT,
    get_AllowSingleSignOnUsingOSPrimaryAccount: unsafe extern "system" fn(CF, *mut i32) -> HRESULT,
    put_AllowSingleSignOnUsingOSPrimaryAccount: unsafe extern "system" fn(CF, i32) -> HRESULT,
}
pub trait IWv2EnvironmentOptions_Impl: windows_core::IUnknownImpl {
    fn get_AdditionalBrowserArguments(&self, value: *mut PWSTR) -> Result<()>;
    fn put_AdditionalBrowserArguments(&self, value: &PCWSTR) -> Result<()>;
    fn get_Language(&self, value: *mut PWSTR) -> Result<()>;
    fn put_Language(&self, value: &PCWSTR) -> Result<()>;
    fn get_TargetCompatibleBrowserVersion(&self, value: *mut PWSTR) -> Result<()>;
    fn put_TargetCompatibleBrowserVersion(&self, value: &PCWSTR) -> Result<()>;
    fn get_AllowSingleSignOnUsingOSPrimaryAccount(&self, allow: *mut i32) -> Result<()>;
    fn put_AllowSingleSignOnUsingOSPrimaryAccount(&self, allow: i32) -> Result<()>;
}
impl IWv2EnvironmentOptions_Vtbl {
    pub const fn new<Identity: IWv2EnvironmentOptions_Impl, const OFFSET: isize>() -> Self {
        macro_rules! getter {
            ($name:ident, $trait:ident) => {{
                unsafe extern "system" fn $name<
                    Identity: IWv2EnvironmentOptions_Impl,
                    const OFFSET: isize,
                >(
                    this: CF,
                    value: *mut PWSTR,
                ) -> HRESULT {
                    unsafe {
                        let this: &Identity =
                            &*((this as *const *const ()).offset(OFFSET) as *const Identity);
                        IWv2EnvironmentOptions_Impl::$trait(this, value).into()
                    }
                }
                $name::<Identity, OFFSET>
            }};
        }
        Self {
            base__: IUnknown_Vtbl::new::<Identity, OFFSET>(),
            get_AdditionalBrowserArguments: getter!(ga, get_AdditionalBrowserArguments),
            put_AdditionalBrowserArguments: {
                unsafe extern "system" fn f<
                    Identity: IWv2EnvironmentOptions_Impl,
                    const OFFSET: isize,
                >(
                    this: CF,
                    a: PCWSTR,
                ) -> HRESULT {
                    unsafe {
                        let this: &Identity =
                            &*((this as *const *const ()).offset(OFFSET) as *const Identity);
                        IWv2EnvironmentOptions_Impl::put_AdditionalBrowserArguments(this, &a).into()
                    }
                }
                f::<Identity, OFFSET>
            },
            get_Language: getter!(gl, get_Language),
            put_Language: {
                unsafe extern "system" fn f<
                    Identity: IWv2EnvironmentOptions_Impl,
                    const OFFSET: isize,
                >(
                    this: CF,
                    a: PCWSTR,
                ) -> HRESULT {
                    unsafe {
                        let this: &Identity =
                            &*((this as *const *const ()).offset(OFFSET) as *const Identity);
                        IWv2EnvironmentOptions_Impl::put_Language(this, &a).into()
                    }
                }
                f::<Identity, OFFSET>
            },
            get_TargetCompatibleBrowserVersion: getter!(gt, get_TargetCompatibleBrowserVersion),
            put_TargetCompatibleBrowserVersion: {
                unsafe extern "system" fn f<
                    Identity: IWv2EnvironmentOptions_Impl,
                    const OFFSET: isize,
                >(
                    this: CF,
                    a: PCWSTR,
                ) -> HRESULT {
                    unsafe {
                        let this: &Identity =
                            &*((this as *const *const ()).offset(OFFSET) as *const Identity);
                        IWv2EnvironmentOptions_Impl::put_TargetCompatibleBrowserVersion(this, &a)
                            .into()
                    }
                }
                f::<Identity, OFFSET>
            },
            get_AllowSingleSignOnUsingOSPrimaryAccount: {
                unsafe extern "system" fn f<
                    Identity: IWv2EnvironmentOptions_Impl,
                    const OFFSET: isize,
                >(
                    this: CF,
                    a: *mut i32,
                ) -> HRESULT {
                    unsafe {
                        let this: &Identity =
                            &*((this as *const *const ()).offset(OFFSET) as *const Identity);
                        IWv2EnvironmentOptions_Impl::get_AllowSingleSignOnUsingOSPrimaryAccount(
                            this, a,
                        )
                        .into()
                    }
                }
                f::<Identity, OFFSET>
            },
            put_AllowSingleSignOnUsingOSPrimaryAccount: {
                unsafe extern "system" fn f<
                    Identity: IWv2EnvironmentOptions_Impl,
                    const OFFSET: isize,
                >(
                    this: CF,
                    a: i32,
                ) -> HRESULT {
                    unsafe {
                        let this: &Identity =
                            &*((this as *const *const ()).offset(OFFSET) as *const Identity);
                        IWv2EnvironmentOptions_Impl::put_AllowSingleSignOnUsingOSPrimaryAccount(
                            this, a,
                        )
                        .into()
                    }
                }
                f::<Identity, OFFSET>
            },
        }
    }
    pub fn matches(iid: &windows_core::GUID) -> bool {
        iid == &<IWv2EnvironmentOptions as Interface>::IID
    }
}
impl windows_core::RuntimeName for IWv2EnvironmentOptions {}

/// App-side options object: only `AdditionalBrowserArguments` carries a
/// payload (debug/test CDP flag); every other getter yields empty/false.
/// CoTaskMem-allocated NUL-terminated UTF-16 copy — ownership transfers to
/// the runtime, which frees it with `CoTaskMemFree`.
unsafe fn alloc_lpwstr(value: &str) -> Result<PWSTR> {
    let encoded: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let p = CoTaskMemAlloc(encoded.len() * 2) as *mut u16;
        if p.is_null() {
            return Err(windows_core::Error::from_hresult(HRESULT(-2147024882)));
        }
        std::ptr::copy_nonoverlapping(encoded.as_ptr(), p, encoded.len());
        Ok(PWSTR(p))
    }
}

#[implement(IWv2EnvironmentOptions)]
struct EnvOptions {
    browser_args: String,
}

impl IWv2EnvironmentOptions_Impl for EnvOptions_Impl {
    fn get_AdditionalBrowserArguments(&self, value: *mut PWSTR) -> Result<()> {
        // Out strings from caller-implemented options are CoTaskMem-owned by
        // the runtime once read.
        unsafe { *value = alloc_lpwstr(&self.browser_args)? };
        Ok(())
    }
    fn put_AdditionalBrowserArguments(&self, _v: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn get_Language(&self, value: *mut PWSTR) -> Result<()> {
        unsafe { *value = alloc_lpwstr("")? };
        Ok(())
    }
    fn put_Language(&self, _v: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn get_TargetCompatibleBrowserVersion(&self, value: *mut PWSTR) -> Result<()> {
        // WebView2 rejects an empty value — the GA baseline accepts every
        // supported runtime (mirrors windows-webview's own default).
        unsafe { *value = alloc_lpwstr("86.0.616.0")? };
        Ok(())
    }
    fn put_TargetCompatibleBrowserVersion(&self, _v: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn get_AllowSingleSignOnUsingOSPrimaryAccount(&self, allow: *mut i32) -> Result<()> {
        unsafe { *allow = 0 };
        Ok(())
    }
    fn put_AllowSingleSignOnUsingOSPrimaryAccount(&self, _allow: i32) -> Result<()> {
        Ok(())
    }
}

/// The shared WebView2 environment — one for the whole process, kept alive
/// for the lifetime of the app (the browser processes exit when the last
/// controller closes).
pub struct CompEnvironment {
    env3: IWv2Environment3,
}

impl CompEnvironment {
    /// Creates the environment, pumping the UI thread until the loader calls
    /// back. `browser_args` feeds `AdditionalBrowserArguments` (debug CDP).
    pub fn create(user_data: &std::path::Path, browser_args: &str) -> Result<Self> {
        let _ = std::fs::create_dir_all(user_data);
        let udf = HSTRING::from(user_data.to_string_lossy().as_ref());
        let options: IWv2EnvironmentOptions = EnvOptions {
            browser_args: browser_args.to_string(),
        }
        .into();
        let slot: Slot<IWv2Environment> = slot();
        {
            let sink = slot.clone();
            let handler: IWv2EnvCompleted = EnvCompleted(Cell::new(Some(Box::new(move |r| {
                sink.set(Some(r));
            }))))
            .into();
            let mut hr = unsafe {
                CreateCoreWebView2EnvironmentWithOptions(
                    PCWSTR::null(),
                    PCWSTR::from_raw(udf.as_ptr()),
                    options.as_raw() as CF,
                    handler.as_raw() as CF,
                )
            };
            tracing::debug!(?hr, "webview_comp: env create (with options)");
            if hr.is_err() {
                hr = unsafe {
                    CreateCoreWebView2EnvironmentWithOptions(
                        PCWSTR::null(),
                        PCWSTR::from_raw(udf.as_ptr()),
                        std::ptr::null_mut(),
                        handler.as_raw() as CF,
                    )
                };
                tracing::debug!(?hr, "webview_comp: env create (null options)");
            }
            hr.ok()?;
        }
        let env = pump(&slot)?;
        let env3 = env.cast()?;
        Ok(Self { env3 })
    }
}

/// WebView2's default background: fully transparent so the host window's DWM
/// material shows through wherever the page does not paint.
const TRANSPARENT: Wv2Color = Wv2Color {
    a: 0,
    r: 0,
    g: 0,
    b: 0,
};

/// A WebView hosted by `ICoreWebView2CompositionController` inside our own
/// DirectComposition visual tree. `close()` must run before the host HWND
/// dies (call it from `WM_DESTROY`).
pub struct CompWebview {
    comp: IWv2CompositionController,
    ctl3: IWv2Controller3,
    webview: IWv2,
    device: IDCompositionDevice,
    target: IDCompositionTarget,
    /// Kept for lifetime only — `RootVisualTarget` owns the on-screen role.
    _visual: IDCompositionVisual,
    cursor: Rc<Cell<HCURSOR>>,
    /// Outstanding `navigate_to_string` calls; each mints one navigation
    /// the `NavigationStarting` gate lets through (see `NavigationStarting`).
    nav_tokens: Rc<Cell<usize>>,
    _env: IWv2Environment3,
    _registrations: Vec<i64>,
    _handlers: Vec<IUnknown>,
}

impl CompWebview {
    /// Creates the DComp tree + composition controller, wires messaging and
    /// input, and navigates to `html`. `on_message` receives each posted JSON.
    pub fn create(
        env: &CompEnvironment,
        hwnd: HWND,
        dpi: u32,
        client: (i32, i32),
        html: &str,
        on_message: impl Fn(String) + 'static,
    ) -> Result<Self> {
        // 1. DirectComposition device + target + root visual.
        let device: IDCompositionDevice =
            unsafe { DCompositionCreateDevice(Option::<&IDXGIDevice>::None).map_err(w62)? };
        let target = unsafe {
            device
                .CreateTargetForHwnd(DCompHwnd(hwnd.0), true)
                .map_err(w62)?
        };
        let visual = unsafe { device.CreateVisual().map_err(w62)? };
        unsafe { target.SetRoot(&visual).map_err(w62)? };

        // 2. The composition controller (nested pump until the handler fires).
        let slot: Slot<IWv2CompositionController> = slot();
        {
            let slot = slot.clone();
            let handler: IWv2CompControllerCompleted =
                CompCompleted(Cell::new(Some(Box::new(move |r| {
                    slot.set(Some(r));
                }))))
                .into();
            unsafe {
                env.env3.CreateCoreWebView2CompositionController(
                    hwnd.0,
                    Interface::as_raw(&handler) as *const IWv2CompControllerCompleted,
                )?;
            }
        }
        let comp = pump(&slot)?;
        let ctl3: IWv2Controller3 = comp.cast()?;
        let webview = unsafe { ctl3.CoreWebView2()? };

        // 3. Page hosting switches: transparent surface + raw-pixel bounds.
        unsafe {
            ctl3.put_DefaultBackgroundColor(TRANSPARENT)?;
            ctl3.put_BoundsMode(0)?; // COREWEBVIEW2_BOUNDS_MODE_USE_RAW_PIXELS
            let (w, h) = client;
            ctl3.put_Bounds(RECT {
                left: 0,
                top: 0,
                right: w,
                bottom: h,
            })?;
            ctl3.put_RasterizationScale(f64::from(dpi) / 96.0)?;
            ctl3.put_ShouldDetectMonitorScaleChanges(true)?;
            if let Ok(settings) = webview.Settings() {
                let _ = settings.put_AreDefaultContextMenusEnabled(false);
                let _ = settings.put_IsStatusBarEnabled(false);
                let _ = settings.put_IsZoomControlEnabled(false);
                // No page we host should ever reach devtools, a native
                // alert()/prompt() dialog, or the browser accelerator
                // table (F12/Ctrl+key) — widget JS comes from bundled
                // .cde themes.
                let _ = settings.put_AreDevToolsEnabled(false);
                let _ = settings.put_AreDefaultScriptDialogsEnabled(false);
                let _ = settings.put_AreBrowserAcceleratorKeysEnabled(false);
            }
        }

        // 4. Page→host JSON and the cursor feed.
        let mut handlers: Vec<IUnknown> = Vec::new();
        let mut tokens = Vec::new();
        {
            let on_message: Rc<dyn Fn(String)> = Rc::new(on_message);
            let h: IWv2WebMessageReceived = WebMessageReceived(on_message).into();
            if let Ok(t) = unsafe {
                webview
                    .add_WebMessageReceived(Interface::as_raw(&h) as *const IWv2WebMessageReceived)
            } {
                tokens.push(t);
                handlers.push(h.cast()?);
            }
        }
        // Hosted pages are all NavigateToString'd local documents —
        // navigation past the ones we mint a token for, or a popup
        // request, is page-initiated from widget/theme JS and denied.
        // One token up front covers the initial load below. The frame handler
        // gets an empty pool and admits only the sandboxed clock preview's
        // about:srcdoc navigation.
        let nav_tokens = Rc::new(Cell::new(1usize));
        {
            let nav: IWv2NavigationStarting = NavigationStarting {
                minted: nav_tokens.clone(),
                allow_srcdoc: false,
            }
            .into();
            if let Ok(t) = unsafe {
                webview.add_NavigationStarting(
                    Interface::as_raw(&nav) as *const IWv2NavigationStarting,
                )
            } {
                tokens.push(t);
                handlers.push(nav.cast()?);
            }
            let frame_nav: IWv2NavigationStarting = NavigationStarting {
                minted: Rc::new(Cell::new(0)),
                allow_srcdoc: true,
            }
            .into();
            if let Ok(t) = unsafe {
                webview.add_FrameNavigationStarting(
                    Interface::as_raw(&frame_nav) as *const IWv2NavigationStarting
                )
            } {
                tokens.push(t);
                handlers.push(frame_nav.cast()?);
            }
            let popup: IWv2NewWindowRequested = NewWindowRequested.into();
            if let Ok(t) = unsafe {
                webview.add_NewWindowRequested(
                    Interface::as_raw(&popup) as *const IWv2NewWindowRequested
                )
            } {
                tokens.push(t);
                handlers.push(popup.cast()?);
            }
        }
        let cursor = Rc::new(Cell::new(std::ptr::null_mut()));
        {
            let comp_rc = comp.clone();
            let cursor_rc = cursor.clone();
            let update: Rc<RefCell<dyn FnMut(&IWv2CompositionController)>> =
                Rc::new(RefCell::new(move |sender: &IWv2CompositionController| {
                    let _ = sender;
                    let c = unsafe { comp_rc.Cursor().unwrap_or(std::ptr::null_mut()) };
                    cursor_rc.set(c);
                }));
            let h: IWv2CursorChanged = CursorChanged(update).into();
            if let Ok(t) =
                unsafe { comp.add_CursorChanged(Interface::as_raw(&h) as *const IWv2CursorChanged) }
            {
                tokens.push(t);
                handlers.push(h.cast()?);
            }
        }

        // 5. Root visual target → visible → commit.
        unsafe {
            comp.put_RootVisualTarget(windows::core::Interface::as_raw(&visual) as CF)?;
            ctl3.put_IsVisible(true)?;
            device.Commit().map_err(w62)?;
            // Re-assert the raw-pixel bounds *after* the visual attach: the
            // runtime can drop the pre-attach rect and keep rendering the
            // page at a stale smaller size in the window's corner.
            let (w, h) = client;
            ctl3.put_Bounds(RECT {
                left: 0,
                top: 0,
                right: w,
                bottom: h,
            })?;
        }

        // 6. Load the page.
        unsafe {
            webview.NavigateToString(&HSTRING::from(html))?;
        }

        Ok(Self {
            comp,
            ctl3,
            webview,
            device,
            target,
            _visual: visual,
            cursor,
            nav_tokens,
            _env: env.env3.clone(),
            _registrations: tokens,
            _handlers: handlers,
        })
    }

    /// Resize the WebView to the raw-pixel client rect (`WM_SIZE`).
    pub fn set_bounds(&self, w: i32, h: i32) {
        unsafe {
            let _ = self.ctl3.put_Bounds(RECT {
                left: 0,
                top: 0,
                right: w,
                bottom: h,
            });
        }
    }

    pub fn set_rasterization_scale(&self, dpi: u32) {
        unsafe {
            let _ = self.ctl3.put_RasterizationScale(f64::from(dpi) / 96.0);
        }
    }

    /// Re-asserts the transparent surface after a desktop composition-band
    /// rebuild (theme apply re-creates the wallpaper + effects surfaces and
    /// the WebView's companion window can lose alpha to the churn):
    /// transparent background, the visual → target attach, a bounds/dpi
    /// re-sync, and a `Commit` so a detached tree re-binds. Idempotent.
    ///
    /// `put_IsVisible(true)` additionally re-marks the page visible: host
    /// visibility churn can leave the runtime thinking the page is hidden,
    /// which freezes `requestAnimationFrame` (canvas widgets render nothing
    /// after a resize clears them). It stays one-directional — cycling the
    /// flag off hides the companion and visibly flickers the widget, and
    /// the re-show re-arms the input twin's capture.
    pub fn rearm_transparency(&self, dpi: u32, client: (i32, i32)) {
        unsafe {
            let _ = self.ctl3.put_IsVisible(true);
            let _ = self.ctl3.put_DefaultBackgroundColor(TRANSPARENT);
            let _ = self.target.SetRoot(&self._visual);
            let _ = self
                .comp
                .put_RootVisualTarget(windows::core::Interface::as_raw(&self._visual) as CF);
            self.set_bounds(client.0, client.1);
            self.set_rasterization_scale(dpi);
            self.notify_parent_window_position_changed();
            let _ = self.device.Commit();
        }
    }

    /// One-directional visibility assert — the runtime can flip its own
    /// `IsVisible` tracking off mid-churn (modal resize, band rebuild),
    /// which freezes the page's `requestAnimationFrame` and leaves a just-
    /// resized canvas blank. Re-asserting `true` is idempotent and never
    /// flickers (the off-half of a toggle is what hides the companion).
    pub fn assert_visible(&self) {
        unsafe {
            let _ = self.ctl3.put_IsVisible(true);
        }
    }

    /// The runtime's own visibility flag — diagnostics only.
    pub fn is_visible(&self) -> Option<bool> {
        unsafe { self.ctl3.get_IsVisible().ok() }
    }

    /// `WM_SETFOCUS` — hands the keyboard to the WebView2 input site; without
    /// it a composition-hosted page never sees a key.
    pub fn move_focus(&self) {
        unsafe {
            let _ = self.ctl3.MoveFocus(0); // PROGRAMMATIC
        }
    }

    pub fn notify_parent_window_position_changed(&self) {
        unsafe {
            let _ = self.ctl3.NotifyParentWindowPositionChanged();
        }
    }

    /// `WM_MOUSEMOVE`/buttons/wheel/leave — forwarded as `SendMouseInput`.
    /// `vk` is the message's `MK_*` low word (values match the
    /// `COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS` bit order).
    pub fn send_mouse(&self, kind: i32, vk: i32, mouse_data: u32, x: i32, y: i32) {
        unsafe {
            let _ = self
                .comp
                .SendMouseInput(kind, vk, mouse_data, POINT { x, y });
        }
    }

    /// The cursor the page last asked for (`WM_SETCURSOR` uses it; null →
    /// fall back to `SystemCursorId`'s stock cursor).
    pub fn cursor(&self) -> HCURSOR {
        self.cursor.get()
    }

    pub fn system_cursor_id(&self) -> u32 {
        unsafe { self.comp.SystemCursorId().unwrap_or(0) }
    }

    /// Forwards a host wndproc message to `SendMouseInput`. Returns `true`
    /// when the message was consumed (host returns 0). `kind` values match
    /// `COREWEBVIEW2_MOUSE_EVENT_KIND`, which mirrors the Win32 message ids
    /// for the same events.
    ///
    /// `track_mouse_leave`/`SetCapture`/`ReleaseCapture` live here so both
    /// hosts behave identically.
    pub fn forward_wm(
        &self,
        hwnd: HWND,
        message: u32,
        wparam: usize,
        lparam: isize,
        tracked: &std::cell::Cell<bool>,
    ) -> bool {
        use coredesk_platform::{msg, window};
        const MOUSE_KIND: &[(u32, i32)] = &[
            (0x0200, 512), // WM_MOUSEMOVE
            (0x0201, 513), // WM_LBUTTONDOWN
            (0x0202, 514), // WM_LBUTTONUP
            (0x0203, 515), // WM_LBUTTONDBLCLK
            (0x0204, 516), // WM_RBUTTONDOWN
            (0x0205, 517), // WM_RBUTTONUP
            (0x0206, 518), // WM_RBUTTONDBLCLK
            (0x0207, 519), // WM_MBUTTONDOWN
            (0x0208, 520), // WM_MBUTTONUP
            (0x0209, 521), // WM_MBUTTONDBLCLK
            (0x020B, 523), // WM_XBUTTONDOWN
            (0x020C, 524), // WM_XBUTTONUP
            (0x020D, 525), // WM_XBUTTONDBLCLK
            (0x020A, 522), // WM_MOUSEWHEEL
            (0x020E, 526), // WM_MOUSEHWHEEL
        ];
        match message {
            msg::WM_MOUSELEAVE => {
                tracked.set(false);
                self.send_mouse(675, 0, 0, -1, -1);
                true
            }
            msg::WM_SETCURSOR => true, // handled by the host (needs the cursor cell)
            _ => {
                let Some(&(_, kind)) = MOUSE_KIND.iter().find(|(m, _)| *m == message) else {
                    return false;
                };
                // MOUSEMOVE: arm leave tracking once; click: capture so the
                // page still sees the matching up event off-client.
                if message == msg::WM_MOUSEMOVE && !tracked.replace(true) {
                    window::track_mouse_leave(hwnd);
                }
                if matches!(message, 0x0201 | 0x0204 | 0x0207 | 0x020B) {
                    window::set_capture(hwnd);
                } else if matches!(message, 0x0202 | 0x0205 | 0x0208 | 0x020C) {
                    window::release_capture();
                }
                // Wheel lparam is screen coords; X data rides in wparam hi.
                let (x, y) = if matches!(message, 0x020A | 0x020E) {
                    let pt = window::screen_to_client(
                        hwnd,
                        POINT {
                            x: msg::lo_i16(lparam),
                            y: msg::hi_i16(lparam),
                        },
                    );
                    (pt.x, pt.y)
                } else {
                    (msg::lo_i16(lparam), msg::hi_i16(lparam))
                };
                let mouse_data = match message {
                    0x020A | 0x020E => (msg::hi_u16(wparam) as u16 as i16) as i32 as u32,
                    0x020B..=0x020D => msg::hi_u16(wparam),
                    _ => 0,
                };
                self.send_mouse(kind, msg::lo_u16(wparam) as i32, mouse_data, x, y);
                true
            }
        }
    }

    /// JSON to the page (`post_json` in the old hosts).
    pub fn post_json(&self, json: &str) {
        unsafe {
            let _ = self.webview.PostWebMessageAsJson(&HSTRING::from(json));
        }
    }

    /// Loads a fresh HTML document in place — the widget hosts' design-swap
    /// path (the new page re-posts its ready handshake on load).
    /// PNG snapshot of the current page bitmap. Asynchronous: the runtime
    /// encodes off-thread and posts the completion back to this thread,
    /// where `on_done` runs with the bytes. The memory stream stays alive
    /// inside the completion closure until the runtime finishes writing —
    /// CapturePreview uses the raw stream pointer without owning it.
    pub fn capture_preview_png(
        &self,
        on_done: impl FnOnce(Result<Vec<u8>>) + 'static,
    ) -> Result<()> {
        let (stream_impl, buf) = MemoryStream::new();
        let stream: IMemoryStream = stream_impl.into();
        let raw = Interface::as_raw(&stream) as CF;
        let done: IWv2CapturePreviewCompleted =
            CapturePreviewCompleted(Cell::new(Some(Box::new(move |outcome| {
                // The stream reference inside this closure dies here — after
                // the runtime's final write, so the bytes are settled.
                let _stream = stream;
                on_done(outcome.map(|()| buf.borrow().clone()));
            }))))
            .into();
        unsafe {
            self.webview.CapturePreview(
                raw,
                Interface::as_raw(&done) as *const IWv2CapturePreviewCompleted,
            )?;
        }
        // The runtime addref'd the handler for the async window (same contract
        // the creation handlers rely on); our local reference returns to the
        // closure's one.
        Ok(())
    }

    /// Registers a document-created script (runs ahead of every future
    /// navigation's own page scripts). Used by the preview capture host for
    /// its frozen-clock bake shim; the interactive hosts never need it.
    pub fn add_script_on_document_created(&self, script: &str) -> Result<()> {
        unsafe {
            self.webview
                .AddScriptToExecuteOnDocumentCreated(&HSTRING::from(script))
        }
    }

    pub fn navigate_to_string(&self, html: &str) -> Result<()> {
        // Mint the navigation token the gate consumes for this load;
        // bounded so leftovers can't accumulate into a bypass.
        self.nav_tokens
            .set(self.nav_tokens.get().saturating_add(1).min(4));
        unsafe { self.webview.NavigateToString(&HSTRING::from(html))? };
        Ok(())
    }

    /// `WM_DESTROY`: navigate to `about:blank` to release the page's DOM/JS
    /// heap immediately, close the WebView controller, then detach the root
    /// visual and commit — reversing the attach order keeps DComp from holding
    /// a dead WebView visual.
    pub fn close(self) {
        unsafe {
            let _ = self
                .webview
                .NavigateToString(&HSTRING::from("<html></html>"));
            let _ = self.ctl3.Close();
            let _ = self
                .target
                .SetRoot(Option::<&IDCompositionVisual>::None)
                .map_err(w62);
            let _ = self.device.Commit().map_err(w62);
        }
    }
}
