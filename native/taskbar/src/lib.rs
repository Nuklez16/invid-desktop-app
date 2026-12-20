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

#[cfg(any(windows, test))]
fn bitmap() -> ([u8; 32], [u8; 1024]) {
    // A 16 x 16 monochrome mask (word-aligned rows) and a BGRA colour bitmap.
    let mut mask = [0xff_u8; 32];
    let mut pixels = [0_u8; 16 * 16 * 4];
    for (i, pixel) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let x = (i % 16) as i32 * 2 - 15;
        let y = (i / 16) as i32 * 2 - 15;
        let distance = x * x + y * y;
        if distance <= 16 * 16 {
            mask[i / 8] &= !(128 >> (i % 8));
            pixel.copy_from_slice(if distance <= 144 {
                &[84, 67, 237, 255]
            } else {
                &[255; 4]
            });
        }
    }
    (mask, pixels)
}

#[cfg(windows)]
fn dot() -> Result<HICON> {
    let (mask, pixels) = bitmap();
    // SAFETY: both arrays contain all 16 rows at the specified depths.
    unsafe { CreateIcon(None, 16, 16, 1, 32, mask.as_ptr(), pixels.as_ptr()) }
}

#[cfg(windows)]
pub fn overlay(window: WindowHandle<'_>, description: &str) -> Result<()> {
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
        if description.is_empty() {
            return taskbar.SetOverlayIcon(hwnd, HICON::default(), &text);
        }
        let icon = dot()?;
        let result = taskbar.SetOverlayIcon(hwnd, icon, &text);
        DestroyIcon(icon)?;
        result
    }
}

#[test]
fn mask_matches_alpha_and_leaves_corners_clear() {
    let (mask, pixels) = bitmap();
    let pixels = pixels.as_chunks::<4>().0;
    assert_eq!(pixels[0], [0; 4]);
    assert_eq!(pixels[7 * 16 + 7], [84, 67, 237, 255]);
    assert_eq!(pixels[7], [255; 4]);
    for (i, pixel) in pixels.iter().enumerate() {
        assert_eq!(mask[i / 8] & (128 >> (i % 8)) != 0, pixel[3] == 0);
        assert_eq!(*pixel, pixels[255 - i]);
    }
}
