//! The shell passes a borrowed window handle on its COM-initialized GPUI thread.
#[cfg(windows)]
use raw_window_handle::{RawWindowHandle, WindowHandle};
#[cfg(windows)]
use windows::{
    Win32::{
        Foundation::{COLORREF, HWND},
        Graphics::Dwm::{DWMWA_BORDER_COLOR, DwmSetWindowAttribute},
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        UI::{
            Shell::{ITaskbarList3, TaskbarList},
            WindowsAndMessaging::{
                CreateIcon, DestroyIcon, HICON, IsIconic, IsWindowVisible, SW_HIDE, SW_RESTORE,
                SW_SHOW, ShowWindowAsync,
            },
        },
    },
    core::{HSTRING, Result},
};

/// Draw the window's 1px Windows 11 border in `rgb` (0xRRGGBB).
///
/// GPUI keeps the resize frame but takes the title bar's place for its own,
/// and Windows 11 still outlines the window: in the accent colour when
/// "Show accent colour on title bars and window borders" is on, which reads
/// as a coloured line along the top of a dark window. Windows 10 has no
/// such attribute; there this returns false and changes nothing.
#[cfg(windows)]
pub fn border_color(window: WindowHandle<'_>, rgb: u32) -> bool {
    let RawWindowHandle::Win32(raw) = window.as_raw() else {
        return false;
    };
    let hwnd = HWND(raw.hwnd.get() as *mut _);
    // COLORREF is 0x00BBGGRR.
    let color = COLORREF(((rgb & 0xff) << 16) | (rgb & 0xff00) | ((rgb >> 16) & 0xff));
    // SAFETY: the borrowed handle is live, and the attribute is a COLORREF.
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            (&raw const color).cast(),
            size_of::<COLORREF>() as u32,
        )
        .is_ok()
    }
}

/// Hide the existing window, preserving its session and restore placement.
#[cfg(windows)]
pub fn hide_to_tray(window: WindowHandle<'_>, only_if_minimized: bool) -> bool {
    let RawWindowHandle::Win32(raw) = window.as_raw() else {
        return false;
    };
    let hwnd = HWND(raw.hwnd.get() as *mut _);
    // SAFETY: the borrowed handle is live while these UI-thread commands are queued.
    unsafe {
        if only_if_minimized && !IsIconic(hwnd).as_bool() {
            return false;
        }
        if !IsWindowVisible(hwnd).as_bool() {
            return true;
        }
        ShowWindowAsync(hwnd, SW_HIDE).as_bool()
    }
}

/// Make a hidden/minimized window visible before GPUI activates it.
#[cfg(windows)]
pub fn show_from_tray(window: WindowHandle<'_>) {
    let RawWindowHandle::Win32(raw) = window.as_raw() else {
        return;
    };
    let hwnd = HWND(raw.hwnd.get() as *mut _);
    // SAFETY: the borrowed handle is live while these UI-thread commands are queued.
    unsafe {
        let mode = if IsIconic(hwnd).as_bool() {
            SW_RESTORE
        } else {
            SW_SHOW
        };
        let _ = ShowWindowAsync(hwnd, mode);
    }
}

/// 1.0.0's taskbar badges for 1 to 9 unread messages, then "9+": 32 by 32
/// RGBA.
#[cfg(any(windows, test))]
const OVERLAYS: [&[u8; 32 * 32 * 4]; 10] = [
    include_bytes!("../../icons/overlay-1.rgba"),
    include_bytes!("../../icons/overlay-2.rgba"),
    include_bytes!("../../icons/overlay-3.rgba"),
    include_bytes!("../../icons/overlay-4.rgba"),
    include_bytes!("../../icons/overlay-5.rgba"),
    include_bytes!("../../icons/overlay-6.rgba"),
    include_bytes!("../../icons/overlay-7.rgba"),
    include_bytes!("../../icons/overlay-8.rgba"),
    include_bytes!("../../icons/overlay-9.rgba"),
    include_bytes!("../../icons/overlay-9plus.rgba"),
];

/// The badge for `count` unread messages (at least one) as a 32 x 32
/// monochrome mask (word-aligned rows) and a BGRA colour bitmap.
#[cfg(any(windows, test))]
fn bitmap(count: u64) -> ([u8; 128], [u8; 32 * 32 * 4]) {
    let rgba = OVERLAYS[(count.clamp(1, 10) - 1) as usize];
    let mut mask = [0xff_u8; 128];
    let mut pixels = [0_u8; 32 * 32 * 4];
    for (i, (out, [r, g, b, a])) in pixels
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(rgba.as_chunks::<4>().0.iter().copied())
        .enumerate()
    {
        if a != 0 {
            mask[i / 8] &= !(128 >> (i % 8));
        }
        *out = [b, g, r, a];
    }
    (mask, pixels)
}

#[cfg(windows)]
fn badge(count: u64) -> Result<HICON> {
    let (mask, pixels) = bitmap(count);
    // SAFETY: both arrays contain all 32 rows at the specified depths.
    unsafe { CreateIcon(None, 32, 32, 1, 32, mask.as_ptr(), pixels.as_ptr()) }
}

/// Show `count` on the taskbar button, as 1.0.0 did; no badge at zero.
#[cfg(windows)]
pub fn overlay(window: WindowHandle<'_>, count: u64, description: &str) -> Result<()> {
    let RawWindowHandle::Win32(raw) = window.as_raw() else {
        return Ok(());
    };
    let hwnd = HWND(raw.hwnd.get() as *mut _);
    let text = HSTRING::from(description);
    // SAFETY: use the system taskbar class on this thread. The window borrow
    // covers the synchronous call. Explorer copies the icon before returning.
    unsafe {
        let taskbar: ITaskbarList3 = CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER)?;
        taskbar.HrInit()?;
        if count == 0 {
            return taskbar.SetOverlayIcon(hwnd, HICON::default(), &text);
        }
        let icon = badge(count)?;
        let result = taskbar.SetOverlayIcon(hwnd, icon, &text);
        DestroyIcon(icon)?;
        result
    }
}

#[test]
fn badges_follow_the_count_and_mask_matches_alpha() {
    let (mask, pixels) = bitmap(3);
    let pixels = pixels.as_chunks::<4>().0;
    let rgba = OVERLAYS[2].as_chunks::<4>().0;
    for (i, (pixel, [r, g, b, a])) in pixels.iter().zip(rgba).enumerate() {
        assert_eq!(*pixel, [*b, *g, *r, *a]);
        assert_eq!(mask[i / 8] & (128 >> (i % 8)) != 0, *a == 0);
    }
    // Corners stay clear; past nine is "9+".
    assert_eq!(pixels[0][3], 0);
    assert_eq!(bitmap(10).1, bitmap(250).1);
    assert_ne!(bitmap(9).1, bitmap(10).1);
}
