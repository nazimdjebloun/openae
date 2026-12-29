//! Window-level effects the OS draws, outside GPUI's frames: the open and
//! close animation, the frame's shadow, how active a window looks, and
//! opening it maximized. All of them do nothing off Windows.

use gpui_kit::{App, Bounds, Pixels, Window, WindowBackgroundAppearance};

/// Puts `window`'s backdrop right after GPUI changed it.
///
/// Changing the material leaves state behind: an acrylic accent policy, or a
/// backdrop the window had before. That state can stop the new material from
/// showing (Mica after Solid, for one), and can leave the window painting a
/// plain white fill. This clears both, sets the material asked for and
/// repaints the frame.
pub fn set_backdrop(window: &Window, appearance: WindowBackgroundAppearance) {
    #[cfg(target_os = "windows")]
    imp::set_backdrop(window, appearance);
    #[cfg(not(target_os = "windows"))]
    let _ = (window, appearance);
}

/// Keeps the OS glass material on its active look while another window has
/// focus. Windows has DWM replace Mica and Acrylic with a flat inactive fill
/// when a window deactivates; the active look is chosen by the window's
/// non-client state, which `WM_NCACTIVATE` sets. Answering that message as
/// active keeps the material, while GPUI still gets real activation through
/// `WM_ACTIVATE`.
pub fn keep_glass_active(window: &Window) {
    #[cfg(target_os = "windows")]
    imp::keep_glass_active(window);
    #[cfg(not(target_os = "windows"))]
    let _ = window;
}

/// Tells the OS whether `window` is dark, which decides the shade of its
/// acrylic or mica. GPUI passes on the OS appearance, so without this a light
/// theme on a dark Windows lies on dark glass and turns grey, and the other
/// way round. GPUI sets its own again when the OS appearance changes, so call
/// this after that too.
pub fn set_dark(window: &Window, dark: bool) {
    #[cfg(target_os = "windows")]
    imp::set_dark(window, dark);
    #[cfg(not(target_os = "windows"))]
    let _ = (window, dark);
}

/// Turns the OS open and close animation for `window` off (`false`) or back
/// on (`true`).
///
/// On Windows that animation draws a flat snapshot of the window, without
/// its acrylic or mica backdrop, which only appears once the animation ends:
/// a frosted window flashes opaque as it opens. With it off the backdrop is
/// there from the first frame, and the window fades its own content in
/// instead. Turn it off inside the `open_window` builder, before the window
/// is first shown, and back on just before closing, so the close still
/// fades out.
pub fn set_system_transitions(window: &Window, enabled: bool) {
    #[cfg(target_os = "windows")]
    imp::set_transitions(window, enabled);
    #[cfg(not(target_os = "windows"))]
    let _ = (window, enabled);
}

/// Maximizes `window`, which opened as large as the screen, without the
/// animation. `normal` are the bounds it goes back to. Call it in the
/// `open_window` builder.
pub fn maximize_over(window: &Window, normal: Bounds<Pixels>, cx: &App) {
    #[cfg(target_os = "windows")]
    imp::maximize_over(window, normal, cx);
    #[cfg(not(target_os = "windows"))]
    let _ = (window, normal, cx);
}

/// Whether `window` is minimized and will be maximized again after that.
/// GPUI takes it for a window of its normal size meanwhile.
pub fn returns_maximized(window: &Window) -> bool {
    #[cfg(target_os = "windows")]
    return imp::returns_maximized(window);
    #[cfg(not(target_os = "windows"))]
    {
        let _ = window;
        false
    }
}

/// Drops the OS frame around `window`, and with it the drop shadow Windows
/// draws for framed windows, keeping the rounded corners. For a window that
/// draws its own title bar and floats over the app, where that shadow reads
/// as a dark smudge on a light theme. Call it in the `open_window` builder.
pub fn remove_frame_shadow(window: &Window) {
    #[cfg(target_os = "windows")]
    imp::remove_frame_shadow(window);
    #[cfg(not(target_os = "windows"))]
    let _ = window;
}

/// Makes the window that owns `window` look as active as `window` is.
///
/// While a modal window has focus, Windows draws its owner inactive, and an
/// inactive acrylic window drops to a flat fill; closing the modal flips the
/// owner back to glass, which flashes the whole app. Mirroring the modal's
/// state onto its owner keeps the app on glass throughout.
pub fn mirror_activation_to_owner(window: &Window, active: bool) {
    #[cfg(target_os = "windows")]
    imp::mirror_activation_to_owner(window, active);
    #[cfg(not(target_os = "windows"))]
    let _ = (window, active);
}

/// Lets the openAE that runs already come to the front. Windows allows that
/// only to the program the user is in, which is this one for now.
pub fn let_others_to_front() {
    #[cfg(target_os = "windows")]
    imp::let_others_to_front();
}

/// Whether the desktop can blur what is behind a window.
///
/// Windows (acrylic/mica) and macOS blur natively. On Wayland the compositor
/// must offer `ext-background-effect-v1` with its blur capability, or the older
/// KDE blur protocol; KDE Plasma 6.7+ and GNOME 51+ implement the former, and
/// X11 has no blur request without extra compositor setup. Without blur the
/// window stays opaque; on Linux Glass paints a blurred wallpaper behind the
/// cards instead (`ui::wallpaper`). `OPENAE_BLUR` forces the translucent window
/// for a desktop that blurs some other way.
pub fn blur_available() -> bool {
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    {
        true
    }
    #[cfg(target_os = "linux")]
    {
        linux_blur_available()
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        false
    }
}

#[cfg(target_os = "linux")]
fn linux_blur_available() -> bool {
    match std::env::var("OPENAE_BACKDROP").as_deref() {
        Ok("blur" | "mica" | "mica-alt" | "transparent") => return true,
        Ok("opaque") => return false,
        _ => {}
    }
    if std::env::var_os("OPENAE_BLUR").is_some_and(|value| value.to_string_lossy().as_ref() != "0")
    {
        return true;
    }
    wayland_blur::available()
}

/// Asks the Wayland compositor, through a connection of our own, whether it can
/// blur behind a window. GPUI binds the same protocols for its windows; this
/// reads the `capabilities` event GPUI doesn't expose. The answer is kept for
/// the life of the process.
#[cfg(target_os = "linux")]
mod wayland_blur {
    use std::sync::OnceLock;

    use wayland_client::{
        Connection, Dispatch, QueueHandle,
        globals::{GlobalListContents, registry_queue_init},
        protocol::wl_registry,
    };
    use wayland_protocols::ext::background_effect::v1::client::ext_background_effect_manager_v1::{
        self, Capability, ExtBackgroundEffectManagerV1,
    };

    static AVAILABLE: OnceLock<bool> = OnceLock::new();

    pub(super) fn available() -> bool {
        *AVAILABLE.get_or_init(probe)
    }

    #[derive(Default)]
    struct Probe {
        blur: bool,
    }

    impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Probe {
        fn event(
            _: &mut Self,
            _: &wl_registry::WlRegistry,
            _: wl_registry::Event,
            _: &GlobalListContents,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<ExtBackgroundEffectManagerV1, ()> for Probe {
        fn event(
            state: &mut Self,
            _: &ExtBackgroundEffectManagerV1,
            event: ext_background_effect_manager_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let ext_background_effect_manager_v1::Event::Capabilities { flags } = event {
                state.blur = flags
                    .into_result()
                    .is_ok_and(|flags| flags.contains(Capability::Blur));
            }
        }
    }

    fn probe() -> bool {
        let Ok(connection) = Connection::connect_to_env() else {
            return false;
        };
        let Ok((globals, mut queue)) = registry_queue_init::<Probe>(&connection) else {
            return false;
        };
        let qh = queue.handle();
        let has_kde_blur = globals.contents().with_list(|globals| {
            globals
                .iter()
                .any(|global| global.interface == "org_kde_kwin_blur_manager")
        });
        if let Ok(manager) = globals.bind::<ExtBackgroundEffectManagerV1, _, _>(&qh, 1..=1, ()) {
            let mut probe = Probe::default();
            let blurred = queue.roundtrip(&mut probe).is_ok() && probe.blur;
            manager.destroy();
            if blurred {
                return true;
            }
        }
        has_kde_blur
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use gpui_kit::{App, Bounds, Pixels, Window, WindowBackgroundAppearance};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::{FALSE, HWND, LPARAM, LRESULT, RECT, TRUE, WPARAM};
    use windows::Win32::Graphics::Dwm::{
        DWM_SYSTEMBACKDROP_TYPE, DWM_WINDOW_CORNER_PREFERENCE, DWMSBT_AUTO, DWMSBT_MAINWINDOW,
        DWMSBT_TABBEDWINDOW, DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE,
        DWMWA_TRANSITIONS_FORCEDISABLED, DWMWA_USE_IMMERSIVE_DARK_MODE,
        DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DWMWINDOWATTRIBUTE, DwmSetWindowAttribute,
    };
    use windows::Win32::Graphics::Gdi::{RDW_ALLCHILDREN, RDW_FRAME, RDW_INVALIDATE, RedrawWindow};
    use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{
        ASFW_ANY, AllowSetForegroundWindow, DefWindowProcW, GW_OWNER, GWL_EXSTYLE, GWL_STYLE,
        GetClientRect, GetWindow, GetWindowLongPtrW, GetWindowPlacement, GetWindowRect,
        PostMessageW, SW_SHOWMAXIMIZED, SW_SHOWMINIMIZED, SWP_FRAMECHANGED, SWP_NOACTIVATE,
        SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPlacement, SetWindowPos,
        ShowWindow, WINDOWPLACEMENT, WM_NCACTIVATE, WPF_RESTORETOMAXIMIZED, WS_CAPTION,
        WS_EX_DLGMODALFRAME, WS_EX_WINDOWEDGE, WS_SYSMENU,
    };
    use windows::core::BOOL;

    /// The undocumented accent policy GPUI sets for acrylic blur on builds
    /// without a system backdrop.
    #[repr(C)]
    struct AccentPolicy {
        state: i32,
        flags: i32,
        gradient_color: u32,
        animation_id: i32,
    }

    #[repr(C)]
    struct CompositionAttributeData {
        attribute: i32,
        data: *mut core::ffi::c_void,
        size_of_data: usize,
    }

    const WCA_ACCENT_POLICY: i32 = 19;
    const ACCENT_DISABLED: i32 = 0;

    // `raw-dylib`: user32's import library does not export this undocumented
    // function, so link it by name at load time.
    #[link(name = "user32", kind = "raw-dylib")]
    unsafe extern "system" {
        fn SetWindowCompositionAttribute(hwnd: HWND, data: *mut CompositionAttributeData) -> BOOL;
    }

    /// `window`'s HWND. The trait's handle, not GPUI's own
    /// `Window::window_handle`.
    fn hwnd(window: &Window) -> Option<HWND> {
        let handle = HasWindowHandle::window_handle(window).ok()?;
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            return None;
        };
        Some(HWND(handle.hwnd.get() as *mut core::ffi::c_void))
    }

    /// Sets one DWM attribute of `hwnd`, logging a failure.
    fn set_attribute<T>(hwnd: HWND, attribute: DWMWINDOWATTRIBUTE, value: &T, what: &str) {
        // SAFETY: `hwnd` is a live window's handle, borrowed from GPUI for the
        // call, and `value` is the attribute's documented type, read for its
        // size.
        let result = unsafe {
            DwmSetWindowAttribute(
                hwnd,
                attribute,
                (value as *const T).cast(),
                size_of::<T>() as u32,
            )
        };
        if let Err(err) = result {
            host::log::warn(
                "ui",
                format_args!("couldn't set the window's {what}: {err}"),
            );
        }
    }

    /// Sets one DWM attribute and reports whether Windows took it.
    fn try_set_backdrop(hwnd: HWND, backdrop: DWM_SYSTEMBACKDROP_TYPE) -> bool {
        // SAFETY: the attribute's value is a DWM_SYSTEMBACKDROP_TYPE, read for
        // its size; `hwnd` is a live window's handle.
        unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE,
                &backdrop as *const _ as *const _,
                size_of::<DWM_SYSTEMBACKDROP_TYPE>() as u32,
            )
        }
        .is_ok()
    }

    /// Drops an acrylic accent policy an earlier appearance set, so only the
    /// system backdrop draws.
    fn clear_accent_policy(hwnd: HWND) {
        let mut policy = AccentPolicy {
            state: ACCENT_DISABLED,
            flags: 0,
            gradient_color: 0,
            animation_id: 0,
        };
        let mut data = CompositionAttributeData {
            attribute: WCA_ACCENT_POLICY,
            data: (&mut policy as *mut AccentPolicy).cast(),
            size_of_data: size_of::<AccentPolicy>(),
        };
        // SAFETY: the window is our own and live, and `data` describes a
        // value of the documented shape, kept alive for the call.
        let _ = unsafe { SetWindowCompositionAttribute(hwnd, &mut data) };
    }

    pub(super) fn set_backdrop(window: &Window, appearance: WindowBackgroundAppearance) {
        let Some(hwnd) = hwnd(window) else {
            return;
        };
        // Builds before Windows 11 22H2 have no system backdrop; there GPUI's
        // own accent-policy blur is the only acrylic, so leave it alone.
        if !try_set_backdrop(hwnd, DWMSBT_AUTO) {
            return;
        }
        clear_accent_policy(hwnd);
        let target = match appearance {
            WindowBackgroundAppearance::Blurred => DWMSBT_TRANSIENTWINDOW,
            WindowBackgroundAppearance::MicaBackdrop => DWMSBT_MAINWINDOW,
            WindowBackgroundAppearance::MicaAltBackdrop => DWMSBT_TABBEDWINDOW,
            // These two draw no material behind the window.
            WindowBackgroundAppearance::Opaque | WindowBackgroundAppearance::Transparent => {
                DWMSBT_AUTO
            }
        };
        try_set_backdrop(hwnd, target);
        // Frame the window as active so DWM keeps the material while another
        // window has focus.
        // SAFETY: `hwnd` is our own live window; no pointers are passed.
        let _ = unsafe { DefWindowProcW(hwnd, WM_NCACTIVATE, WPARAM(1), LPARAM(-1)) };
        // Show the new material now, not on the next resize or activation.
        // SAFETY: repainting our own live window; no memory is passed.
        let _ = unsafe {
            RedrawWindow(
                Some(hwnd),
                None,
                None,
                RDW_INVALIDATE | RDW_FRAME | RDW_ALLCHILDREN,
            )
        };
    }

    const GLASS_SUBCLASS_ID: usize = 0x4F41;

    unsafe extern "system" fn glass_subclass_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        id: usize,
        _data: usize,
    ) -> LRESULT {
        if msg == WM_NCACTIVATE {
            // Draw the frame as active so DWM keeps the backdrop material.
            // `-1` stops DefWindowProc from repainting the non-client area.
            // Returning TRUE still lets Windows complete the deactivation.
            // SAFETY: `hwnd` is live for the duration of this message.
            let _ = unsafe { DefSubclassProc(hwnd, msg, WPARAM(1), LPARAM(-1)) };
            return LRESULT(1);
        }
        if msg == windows::Win32::UI::WindowsAndMessaging::WM_NCDESTROY {
            // SAFETY: `hwnd` is live until this message finishes.
            let _ = unsafe { RemoveWindowSubclass(hwnd, Some(glass_subclass_proc), id) };
        }
        // SAFETY: forwards the message to the next procedure in the chain.
        unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
    }

    pub(super) fn keep_glass_active(window: &Window) {
        let Some(hwnd) = hwnd(window) else {
            return;
        };
        let result =
            unsafe { SetWindowSubclass(hwnd, Some(glass_subclass_proc), GLASS_SUBCLASS_ID, 0) };
        if !result.as_bool() {
            host::log::warn("ui", "couldn't keep the window's glass active");
        }
        // Paint the active frame once now, before Windows tells it otherwise.
        // SAFETY: `hwnd` is our own live window; no pointers are passed.
        let _ = unsafe { DefWindowProcW(hwnd, WM_NCACTIVATE, WPARAM(1), LPARAM(-1)) };
    }

    pub(super) fn set_dark(window: &Window, dark: bool) {
        let Some(hwnd) = hwnd(window) else {
            return;
        };
        let dark: BOOL = if dark { TRUE } else { FALSE };
        set_attribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark, "glass shade");
    }

    pub(super) fn set_transitions(window: &Window, enabled: bool) {
        if let Some(hwnd) = hwnd(window) {
            allow_transitions(hwnd, enabled);
        }
    }

    fn allow_transitions(hwnd: HWND, enabled: bool) {
        let disabled: BOOL = if enabled { FALSE } else { TRUE };
        set_attribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            &disabled,
            "animation",
        );
    }

    pub(super) fn let_others_to_front() {
        // SAFETY: takes a number and touches no memory of ours. It fails when
        // the user is in another program, which then stays in front.
        let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    }

    fn placement(hwnd: HWND) -> Option<WINDOWPLACEMENT> {
        let mut placement = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        // SAFETY: `hwnd` is our own live window, and `placement` a value that
        // names its size, written for the call.
        unsafe { GetWindowPlacement(hwnd, &mut placement) }.ok()?;
        Some(placement)
    }

    pub(super) fn returns_maximized(window: &Window) -> bool {
        hwnd(window).and_then(placement).is_some_and(|placement| {
            placement.showCmd == SW_SHOWMINIMIZED.0 as u32
                && placement.flags.contains(WPF_RESTORETOMAXIMIZED)
        })
    }

    pub(super) fn maximize_over(window: &Window, normal: Bounds<Pixels>, cx: &App) {
        let Some(hwnd) = hwnd(window) else {
            return;
        };
        let scale = window.scale_factor();
        set_transitions(window, false);
        // Windows calls the window back meanwhile, which needs the app that
        // is borrowed for opening it now.
        cx.spawn(async move |_| {
            if let Err(err) = show_maximized(hwnd, normal, scale) {
                host::log::warn("ui", format_args!("couldn't maximize the window: {err}"));
            }
            allow_transitions(hwnd, true);
        })
        .detach();
    }

    /// GPUI measures a window without its frame, and Windows with it.
    fn show_maximized(hwnd: HWND, normal: Bounds<Pixels>, scale: f32) -> windows::core::Result<()> {
        let (mut outer, mut inner) = (RECT::default(), RECT::default());
        // SAFETY: `hwnd` is our own window. When it closed meanwhile the calls
        // fail. The rectangles are written for the calls.
        unsafe {
            GetWindowRect(hwnd, &mut outer)?;
            GetClientRect(hwnd, &mut inner)?;
        }
        let frame_width = outer.right - outer.left - inner.right;
        let frame_height = outer.bottom - outer.top - inner.bottom;
        let pixels = |length: Pixels| (f32::from(length) * scale).round() as i32;
        let left = pixels(normal.origin.x) - frame_width / 2;
        let top = pixels(normal.origin.y) - frame_height / 2;
        let placement = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            showCmd: SW_SHOWMAXIMIZED.0 as u32,
            rcNormalPosition: RECT {
                left,
                top,
                right: left + pixels(normal.size.width) + frame_width,
                bottom: top + pixels(normal.size.height) + frame_height,
            },
            ..Default::default()
        };
        // Maximized first: from any other state Windows moves the window to its
        // normal bounds on the way.
        // SAFETY: as above, and `placement` names its size.
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWMAXIMIZED);
            SetWindowPlacement(hwnd, &placement)
        }
    }

    pub(super) fn remove_frame_shadow(window: &Window) {
        let Some(hwnd) = hwnd(window) else {
            return;
        };
        // SAFETY: reading and writing the styles of a live window we own, on
        // its own thread; the frame-changed `SetWindowPos` makes Windows
        // recompute the (now empty) frame without moving or sizing it.
        let result = unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
            SetWindowLongPtrW(
                hwnd,
                GWL_STYLE,
                style & !((WS_CAPTION.0 | WS_SYSMENU.0) as isize),
            );
            let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            SetWindowLongPtrW(
                hwnd,
                GWL_EXSTYLE,
                ex_style & !((WS_EX_DLGMODALFRAME.0 | WS_EX_WINDOWEDGE.0) as isize),
            );
            SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
        };
        if let Err(err) = result {
            host::log::warn(
                "ui",
                format_args!("couldn't drop the window's frame: {err}"),
            );
        }
        // A frameless window would otherwise get square corners.
        let corners: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND;
        set_attribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &corners, "corners");
    }

    pub(super) fn mirror_activation_to_owner(window: &Window, active: bool) {
        let Some(hwnd) = hwnd(window) else {
            return;
        };
        // SAFETY: `hwnd` is a live window's handle; asking for its owner
        // reads no memory of ours.
        let Ok(owner) = (unsafe { GetWindow(hwnd, GW_OWNER) }) else {
            return;
        };
        // Posted, not sent: the owner is a GPUI window on this thread, and a
        // sent message would re-enter its window procedure mid-update.
        // SAFETY: `WM_NCACTIVATE` carries a BOOL and no pointers.
        let result = unsafe {
            PostMessageW(
                Some(owner),
                WM_NCACTIVATE,
                WPARAM(usize::from(active)),
                LPARAM(0),
            )
        };
        if let Err(err) = result {
            host::log::warn("ui", format_args!("couldn't keep the window active: {err}"));
        }
    }
}
