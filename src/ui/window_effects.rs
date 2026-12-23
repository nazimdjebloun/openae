//! Window-level effects the OS draws, outside GPUI's frames: the open and
//! close animation, the frame's shadow, and how active a window looks. All
//! of them do nothing off Windows.

use gpui_kit::{Window, WindowBackgroundAppearance};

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

#[cfg(target_os = "windows")]
mod imp {
    use gpui_kit::{Window, WindowBackgroundAppearance};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::{FALSE, HWND, LPARAM, TRUE, WPARAM};
    use windows::Win32::Graphics::Dwm::{
        DWM_SYSTEMBACKDROP_TYPE, DWM_WINDOW_CORNER_PREFERENCE, DWMSBT_AUTO, DWMSBT_MAINWINDOW,
        DWMSBT_TABBEDWINDOW, DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE,
        DWMWA_TRANSITIONS_FORCEDISABLED, DWMWA_USE_IMMERSIVE_DARK_MODE,
        DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DWMWINDOWATTRIBUTE, DwmSetWindowAttribute,
    };
    use windows::Win32::Graphics::Gdi::{RDW_ALLCHILDREN, RDW_FRAME, RDW_INVALIDATE, RedrawWindow};
    use windows::Win32::UI::WindowsAndMessaging::{
        GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetWindow, GetWindowLongPtrW, PostMessageW,
        SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW,
        SetWindowPos, WM_NCACTIVATE, WS_CAPTION, WS_EX_DLGMODALFRAME, WS_EX_WINDOWEDGE, WS_SYSMENU,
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

    pub(super) fn set_dark(window: &Window, dark: bool) {
        let Some(hwnd) = hwnd(window) else {
            return;
        };
        let dark: BOOL = if dark { TRUE } else { FALSE };
        set_attribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark, "glass shade");
    }

    pub(super) fn set_transitions(window: &Window, enabled: bool) {
        let Some(hwnd) = hwnd(window) else {
            return;
        };
        let disabled: BOOL = if enabled { FALSE } else { TRUE };
        set_attribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            &disabled,
            "animation",
        );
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
