//! The shell passes a borrowed window handle on its COM-initialized GPUI thread.
pub mod hotkeys;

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

/// Make a window something to look at only: the mouse goes through it to
/// what is below, in any app, it never takes the focus and it stays above
/// other windows. Its frame goes too, as the system would draw a border and
/// shadow round a transparent window. False if Windows refused, when the
/// window would be in the way of the mouse.
#[cfg(windows)]
pub fn click_through(window: WindowHandle<'_>) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GWL_STYLE, GetWindowLongPtrW, LWA_ALPHA, SetLayeredWindowAttributes,
        SetWindowLongPtrW, WS_BORDER, WS_DLGFRAME, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOPMOST,
        WS_EX_TRANSPARENT, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
    };
    let RawWindowHandle::Win32(raw) = window.as_raw() else {
        return false;
    };
    let address = raw.hwnd.get();
    let hwnd = HWND(address as *mut _);
    let through = (WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE).0 as isize;
    let frame = (WS_BORDER | WS_DLGFRAME | WS_SYSMENU | WS_THICKFRAME).0 as isize;
    // SAFETY: the borrowed handle is live, on its own thread; only its
    // styles are read and written.
    let passes = unsafe {
        let extended = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        SetWindowLongPtrW(
            hwnd,
            GWL_EXSTYLE,
            extended | through | WS_EX_TOPMOST.0 as isize,
        );
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        SetWindowLongPtrW(hwnd, GWL_STYLE, (style & !frame) | WS_POPUP.0 as isize);
        // A layered window shows nothing until it is told its opacity.
        SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA).is_ok()
            && GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & through == through
    };
    to_front(address, true);
    passes
}

/// Take the system's frame off a pop-up that draws its own border.
///
/// GPUI makes a pop-up with no style bits, and Windows gives such a window a
/// caption and frame. GPUI's hidden title bar then takes the top of that
/// frame for the client area, so Windows 10 paints its 1px line, in the
/// accent colour when that is on, down the left, right and bottom edges only.
/// Without the frame the client area is the whole window. It stays where it
/// was on the screen, at the size it was laid out for.
#[cfg(windows)]
pub fn frameless(window: WindowHandle<'_>) {
    if let RawWindowHandle::Win32(raw) = window.as_raw() {
        strip_frame(HWND(raw.hwnd.get() as *mut _), true);
    }
}

/// [`frameless`]'s work; `later` asks from another thread, as `to_front`.
#[cfg(windows)]
fn strip_frame(hwnd: HWND, later: bool) {
    use windows::Win32::{
        Foundation::{POINT, RECT},
        Graphics::Gdi::ClientToScreen,
        UI::WindowsAndMessaging::{
            GWL_EXSTYLE, GWL_STYLE, GetClientRect, GetWindowLongPtrW, SWP_ASYNCWINDOWPOS,
            SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos,
            WS_BORDER, WS_DLGFRAME, WS_EX_CLIENTEDGE, WS_EX_DLGMODALFRAME, WS_EX_WINDOWEDGE,
            WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
        },
    };
    let mut client = RECT::default();
    let mut origin = POINT::default();
    let frame = (WS_BORDER | WS_DLGFRAME | WS_SYSMENU | WS_THICKFRAME).0 as isize;
    let edges = (WS_EX_WINDOWEDGE | WS_EX_CLIENTEDGE | WS_EX_DLGMODALFRAME).0 as isize;
    // SAFETY: the handle is live, on its own thread; only its client area
    // and styles are read, and its styles written.
    let measured = unsafe {
        let measured =
            GetClientRect(hwnd, &mut client).is_ok() && ClientToScreen(hwnd, &mut origin).as_bool();
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        SetWindowLongPtrW(hwnd, GWL_STYLE, (style & !frame) | WS_POPUP.0 as isize);
        let extended = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, extended & !edges);
        measured
    };
    let mut flags = SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_NOZORDER;
    if !measured {
        use windows::Win32::UI::WindowsAndMessaging::{SWP_NOMOVE, SWP_NOSIZE};
        flags |= SWP_NOMOVE | SWP_NOSIZE;
    }
    if later {
        flags |= SWP_ASYNCWINDOWPOS;
    }
    let address = hwnd.0 as isize;
    let place = move || {
        // SAFETY: a handle no longer live makes the call fail, nothing more.
        let _ = unsafe {
            SetWindowPos(
                HWND(address as *mut _),
                None,
                origin.x,
                origin.y,
                client.right - client.left,
                client.bottom - client.top,
                flags,
            )
        };
    };
    if later {
        std::thread::spawn(place);
    } else {
        place();
    }
}

/// Put a window above every other again, without giving it the focus. One
/// that always stays on top is still covered by another such window, as
/// some full-screen games are, once that one is opened or used after it.
#[cfg(windows)]
pub fn raise(window: WindowHandle<'_>) {
    if let RawWindowHandle::Win32(raw) = window.as_raw() {
        to_front(raw.hwnd.get(), false);
    }
}

/// Puts the window at `address` first among those that stay on top, and
/// applies a frame changed since with `new_frame`. This sends the window messages GPUI can't take while it is updating the
/// window, as it is when this is called; asked from another thread,
/// Windows queues them instead.
#[cfg(windows)]
fn to_front(address: isize, new_frame: bool) {
    use windows::Win32::UI::WindowsAndMessaging::{
        HWND_TOPMOST, SWP_ASYNCWINDOWPOS, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        SetWindowPos,
    };
    let mut flags = SWP_ASYNCWINDOWPOS | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE;
    if new_frame {
        flags |= SWP_FRAMECHANGED;
    }
    std::thread::spawn(move || {
        // SAFETY: a handle no longer live makes the call fail, nothing more.
        let _ = unsafe {
            SetWindowPos(
                HWND(address as *mut _),
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                flags,
            )
        };
    });
}

/// The Windows build number (19045 on Windows 10 22H2), or 0 if unknown.
#[cfg(windows)]
pub fn windows_build() -> u32 {
    #[repr(C)]
    struct OsVersionInfo {
        size: u32,
        major: u32,
        minor: u32,
        build: u32,
        platform: u32,
        service_pack: [u16; 128],
    }
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn RtlGetVersion(info: *mut OsVersionInfo) -> i32;
    }
    let mut info = OsVersionInfo {
        size: size_of::<OsVersionInfo>() as u32,
        major: 0,
        minor: 0,
        build: 0,
        platform: 0,
        service_pack: [0; 128],
    };
    // SAFETY: `info` is an OSVERSIONINFOW with its size set. RtlGetVersion,
    // unlike GetVersionExW, reports the real version whatever the manifest.
    let status = unsafe { RtlGetVersion(&mut info) };
    if status == 0 { info.build } else { 0 }
}

/// The first Windows 11 build: from here DWM outlines the whole window.
#[cfg(windows)]
const WINDOWS_11: u32 = 22000;

/// The colour (0xRRGGBB) of the 1px line Windows 10 draws along a window's
/// left, right and bottom edges, for the app to draw along the top itself;
/// `None` on Windows 11, which outlines every edge.
///
/// GPUI's hidden title bar takes the whole top frame for the client area,
/// and on Windows 10 that frame is where the top line lives.
#[cfg(windows)]
pub fn top_line(active: bool) -> Option<u32> {
    use std::sync::OnceLock;
    static BUILD: OnceLock<u32> = OnceLock::new();
    let build = *BUILD.get_or_init(windows_build);
    if build == 0 || build >= WINDOWS_11 {
        return None;
    }
    if !active {
        return Some(INACTIVE_LINE);
    }
    Some(
        accent_on_borders()
            .then(accent)
            .flatten()
            .unwrap_or(ACTIVE_LINE),
    )
}

/// Windows 10's frame line is translucent grey: #262626 at about 66% when
/// active, #555555 at about 50% when not (build 19045, over black and white
/// beside Notepad). Ours is opaque, over the app's own dark top, so it is
/// the colour Windows' line takes over a mid-grey desktop.
#[cfg(windows)]
const ACTIVE_LINE: u32 = 0x454545;
#[cfg(windows)]
const INACTIVE_LINE: u32 = 0x6b6b6b;

/// A DWORD from HKCU's `Software\Microsoft\Windows\DWM`.
#[cfg(windows)]
fn dwm_value(name: windows::core::PCWSTR) -> Option<u32> {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::core::w;
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: the value is a DWORD written into `value`, `size` bytes long.
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\DWM"),
            name,
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut size),
        )
    };
    read.is_ok().then_some(value)
}

/// "Show accent colour on title bars and window borders".
#[cfg(windows)]
fn accent_on_borders() -> bool {
    dwm_value(windows::core::w!("ColorPrevalence")) == Some(1)
}

/// The accent line Windows 10 draws, as 0xRRGGBB: opaque, the
/// colorization colour mixed with light grey by its balance.
#[cfg(windows)]
fn accent() -> Option<u32> {
    use windows::core::w;
    if let Some(colour) = dwm_value(w!("ColorizationColor")) {
        let balance = dwm_value(w!("ColorizationColorBalance")).unwrap_or(100);
        return Some(frame_accent(colour, balance));
    }
    use windows::Win32::Graphics::Dwm::DwmGetColorizationColor;
    use windows::core::BOOL;
    let mut argb = 0u32;
    let mut opaque = BOOL(0);
    // SAFETY: both out-pointers are live locals.
    unsafe { DwmGetColorizationColor(&mut argb, &mut opaque) }.ok()?;
    Some(argb & 0xff_ffff)
}

/// `colour` (0xAARRGGBB) at `balance` percent over #d9d9d9, as Windows 10
/// paints an active frame with the accent on: 0xC40078D7 at 89% (0x59) is
/// the #1883D7 measured beside Notepad.
pub fn frame_accent(colour: u32, balance: u32) -> u32 {
    let balance = balance.min(100);
    let mix = |shift: u32| {
        let c = (colour >> shift) & 0xff;
        ((c * balance + 0xd9 * (100 - balance) + 50) / 100) << shift
    };
    mix(16) | mix(8) | mix(0)
}

/// A key GPUI never reports on Windows: it turns Caps Lock into a modifier
/// change and drops the others, whose virtual keys have no character.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockKey {
    CapsLock,
    ScrollLock,
    NumLock,
    Pause,
}

impl LockKey {
    /// GPUI's (and XKB's) name for the key.
    pub fn name(self) -> &'static str {
        match self {
            LockKey::CapsLock => "caps_lock",
            LockKey::ScrollLock => "scroll_lock",
            LockKey::NumLock => "num_lock",
            LockKey::Pause => "pause",
        }
    }

    /// The key behind a Windows virtual-key code. Ctrl+Pause arrives as
    /// VK_CANCEL.
    pub fn from_virtual_key(vk: u16) -> Option<Self> {
        match vk {
            0x14 => Some(LockKey::CapsLock),
            0x91 => Some(LockKey::ScrollLock),
            0x90 => Some(LockKey::NumLock),
            0x13 | 0x03 => Some(LockKey::Pause),
            _ => None,
        }
    }
}

/// One press or release of a [`LockKey`] in the window, with the modifiers
/// held at the time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LockKeyEvent {
    pub key: LockKey,
    pub down: bool,
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
    pub platform: bool,
}

#[cfg(windows)]
type LockKeySink = Box<dyn Fn(LockKeyEvent)>;

/// Report presses and releases of the [`LockKey`]s while `window` has the
/// keyboard, as GPUI does for other keys. Auto-repeat is left out. Messages
/// pass on unchanged; `sink` runs inside the window procedure, so it should
/// only queue the event.
///
/// It also gives `window` the keyboard back when it is pressed with the
/// mouse while a child window has it (see [`takes_keyboard_back`]).
#[cfg(windows)]
pub fn watch_lock_keys(window: WindowHandle<'_>, sink: impl Fn(LockKeyEvent) + 'static) -> bool {
    use windows::Win32::UI::Shell::SetWindowSubclass;
    let RawWindowHandle::Win32(raw) = window.as_raw() else {
        return false;
    };
    let hwnd = HWND(raw.hwnd.get() as *mut _);
    let sink: Box<LockKeySink> = Box::new(Box::new(sink));
    let data = Box::into_raw(sink) as usize;
    // SAFETY: the handle is live; `data` is freed in WM_NCDESTROY below, or
    // here if the subclass couldn't be set.
    unsafe {
        if SetWindowSubclass(hwnd, Some(lock_key_proc), LOCK_KEY_SUBCLASS, data).as_bool() {
            true
        } else {
            drop(Box::from_raw(data as *mut LockKeySink));
            false
        }
    }
}

#[cfg(windows)]
const LOCK_KEY_SUBCLASS: usize = 0x494b_4c4b;

/// Whether a window message is a mouse button going down on the window
/// itself. Windows gives a window the keyboard when it becomes active, not
/// when it is pressed, and GPUI doesn't ask for it either. So once a child
/// window has the keyboard (Watch together's player, after a press in it),
/// pressing a text box in the app would leave the keys going to the child.
/// A press on the child never reaches here, so the player keeps the
/// keyboard while it is the one being used.
pub fn takes_keyboard_back(message: u32) -> bool {
    // WM_LBUTTONDOWN, WM_RBUTTONDOWN, WM_MBUTTONDOWN, WM_XBUTTONDOWN and
    // WM_NCLBUTTONDOWN.
    matches!(message, 0x0201 | 0x0204 | 0x0207 | 0x020B | 0x00A1)
}

#[cfg(windows)]
unsafe extern "system" fn lock_key_proc(
    hwnd: HWND,
    message: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
    _: usize,
    data: usize,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
    };
    use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{
        WM_KEYDOWN, WM_KEYUP, WM_NCDESTROY, WM_SYSKEYDOWN, WM_SYSKEYUP,
    };
    if takes_keyboard_back(message) {
        use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
        // SAFETY: the handle is this message's own window, on its thread.
        unsafe {
            if GetFocus() != hwnd {
                let _ = SetFocus(Some(hwnd));
            }
        }
    }
    let down = matches!(message, WM_KEYDOWN | WM_SYSKEYDOWN);
    let up = matches!(message, WM_KEYUP | WM_SYSKEYUP);
    // Bit 30: the key was already down, so this is auto-repeat.
    let repeat = down && (lparam.0 >> 30) & 1 == 1;
    if (down || up)
        && !repeat
        && let Some(key) = LockKey::from_virtual_key(wparam.0 as u16)
    {
        // SAFETY: GetKeyState only reads this thread's keyboard state.
        let held = |vk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY| unsafe {
            GetKeyState(vk.0 as i32) < 0
        };
        let event = LockKeyEvent {
            key,
            down,
            control: held(VK_CONTROL),
            alt: held(VK_MENU),
            shift: held(VK_SHIFT),
            platform: held(VK_LWIN) || held(VK_RWIN),
        };
        // SAFETY: `data` is the sink set in `watch_lock_keys`, alive
        // until WM_NCDESTROY.
        let sink = unsafe { &*(data as *const LockKeySink) };
        sink(event);
    }
    if message == WM_NCDESTROY {
        // SAFETY: the window is going; nothing calls this subclass again.
        unsafe {
            let _ = RemoveWindowSubclass(hwnd, Some(lock_key_proc), LOCK_KEY_SUBCLASS);
            drop(Box::from_raw(data as *mut LockKeySink));
        }
    }
    // SAFETY: the arguments are this message's own.
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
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

/// How long since the last keyboard or mouse input anywhere in this
/// Windows session (`GetLastInputInfo`), or None if Windows won't say.
#[cfg(windows)]
pub fn since_input() -> Option<std::time::Duration> {
    use windows::Win32::{
        System::SystemInformation::GetTickCount,
        UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
    };
    let mut info = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: `info` is a sized, writable LASTINPUTINFO for the call.
    let ok = unsafe { GetLastInputInfo(&raw mut info) }.as_bool();
    // SAFETY: no arguments; reads the tick count.
    let now = unsafe { GetTickCount() };
    ok.then(|| std::time::Duration::from_millis(u64::from(input_age(now, info.dwTime))))
}

/// Milliseconds from `last` to `now` on the 32-bit tick count, which
/// wraps after 49.7 days.
pub fn input_age(now: u32, last: u32) -> u32 {
    now.wrapping_sub(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A window made as GPUI makes a pop-up: with no style bits.
    #[cfg(windows)]
    #[test]
    fn a_frameless_popup_is_all_client_area_where_it_was() {
        use windows::Win32::{
            Foundation::{POINT, RECT},
            Graphics::Gdi::ClientToScreen,
            UI::WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, GetClientRect, GetWindowRect, WINDOW_STYLE,
                WS_EX_TOOLWINDOW,
            },
        };
        use windows::core::w;
        // SAFETY: a window of a system class, used and destroyed here.
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!(""),
                WINDOW_STYLE(0),
                100,
                120,
                260,
                280,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let client = || {
                let (mut size, mut at) = (RECT::default(), POINT::default());
                GetClientRect(hwnd, &mut size).unwrap();
                assert!(ClientToScreen(hwnd, &mut at).as_bool());
                (at.x, at.y, size.right, size.bottom)
            };
            let outer = || {
                let mut r = RECT::default();
                GetWindowRect(hwnd, &mut r).unwrap();
                (r.left, r.top, r.right - r.left, r.bottom - r.top)
            };
            let before = client();
            assert_ne!(before, outer(), "Windows gave it a frame");
            strip_frame(hwnd, false);
            assert_eq!(client(), before);
            assert_eq!(outer(), before);
            DestroyWindow(hwnd).unwrap();
        }
    }

    #[test]
    fn input_age_survives_the_tick_count_wrapping() {
        assert_eq!(input_age(5_000, 2_000), 3_000);
        assert_eq!(input_age(1_000, u32::MAX - 999), 2_000);
        assert_eq!(input_age(7, 7), 0);
    }

    /// Two windows that both stay on top, the second opened over the first.
    #[cfg(windows)]
    #[test]
    fn a_raised_window_goes_above_others_that_stay_on_top() {
        use std::time::{Duration, Instant};
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, DispatchMessageW, GW_HWNDNEXT, GetForegroundWindow,
            GetWindow, MSG, PM_REMOVE, PeekMessageW, SW_SHOWNOACTIVATE, ShowWindow,
            WS_EX_NOACTIVATE, WS_EX_TOPMOST, WS_POPUP,
        };
        use windows::core::w;
        // SAFETY: plain system windows, made, used and destroyed here.
        let open = || unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!("invid raise test"),
                WS_POPUP,
                0,
                0,
                8,
                8,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            hwnd
        };
        let above = |a: HWND, b: HWND| {
            let mut next = unsafe { GetWindow(a, GW_HWNDNEXT) };
            while let Ok(hwnd) = next {
                if hwnd == b {
                    return true;
                }
                next = unsafe { GetWindow(hwnd, GW_HWNDNEXT) };
            }
            false
        };
        let (first, second) = (open(), open());
        assert!(above(second, first));

        to_front(first.0 as isize, false);
        let end = Instant::now() + Duration::from_secs(5);
        while !above(first, second) && Instant::now() < end {
            let mut message = MSG::default();
            while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
                unsafe { DispatchMessageW(&message) };
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let raised = above(first, second);
        let focused = unsafe { GetForegroundWindow() } == first;
        unsafe {
            let _ = DestroyWindow(first);
            let _ = DestroyWindow(second);
        }
        assert!(raised);
        assert!(!focused);
    }

    #[test]
    fn accent_lines_match_windows_10() {
        assert_eq!(frame_accent(0xc400_78d7, 0x59), 0x1883d7);
        assert_eq!(frame_accent(0xff12_3456, 100), 0x123456);
        assert_eq!(frame_accent(0xff00_0000, 0), 0xd9d9d9);
    }

    #[test]
    fn a_press_on_the_window_takes_the_keyboard_back() {
        for press in [0x0201, 0x0204, 0x0207, 0x020B, 0x00A1] {
            assert!(takes_keyboard_back(press), "{press:#x}");
        }
        // Moves, releases, wheel and keys leave it where it is.
        for other in [0x0200, 0x0202, 0x020A, 0x0100, 0x0007, 0x0006] {
            assert!(!takes_keyboard_back(other), "{other:#x}");
        }
    }

    #[test]
    fn lock_keys_map_from_their_virtual_keys() {
        assert_eq!(LockKey::from_virtual_key(0x14), Some(LockKey::CapsLock));
        assert_eq!(LockKey::from_virtual_key(0x91), Some(LockKey::ScrollLock));
        assert_eq!(LockKey::from_virtual_key(0x90), Some(LockKey::NumLock));
        assert_eq!(LockKey::from_virtual_key(0x13), Some(LockKey::Pause));
        // Ctrl+Pause sends VK_CANCEL.
        assert_eq!(LockKey::from_virtual_key(0x03), Some(LockKey::Pause));
        assert_eq!(LockKey::from_virtual_key(0x41), None);
        assert_eq!(LockKey::CapsLock.name(), "caps_lock");
        assert_eq!(LockKey::Pause.name(), "pause");
    }
}
