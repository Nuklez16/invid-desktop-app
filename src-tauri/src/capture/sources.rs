//! The screens and windows that can be shared, with a picture of each.

use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT, TRUE};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleBitmap, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, EnumDisplayMonitors, GetDC, GetMonitorInfoW, HALFTONE, HDC, HGDIOBJ,
    HMONITOR, MONITORINFO, MONITORINFOEXW, ReleaseDC, SRCCOPY, SelectObject, SetBrushOrgEx, SetStretchBltMode,
    StretchBlt,
};
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GetClassNameW, GetWindowDisplayAffinity, GetWindowLongW, GetWindowRect, GetWindowTextW,
    GetWindowThreadProcessId, IsHungAppWindow, IsIconic, IsWindow, IsWindowVisible, WDA_NONE, WS_EX_APPWINDOW,
    WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, PCWSTR, PWSTR};

use base64::Engine as _;
use serde::Serialize;

use super::convert::thumbnail_size;

#[derive(Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Screen,
    Window,
}

#[derive(Debug, Serialize)]
pub struct Source {
    /// `screen:<HMONITOR>` or `window:<HWND>`, valid while the source exists.
    pub id: String,
    pub kind: Kind,
    /// "Screen 1", or the window's title.
    pub name: String,
    /// "2560 × 1440 · Main", or the app the window belongs to.
    pub detail: String,
    /// A JPEG about 320 pixels wide, in base64 (a JSON byte array would be
    /// four times the size); None when the picture could not be taken.
    pub thumbnail: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Sources {
    pub sources: Vec<Source>,
    /// Whether this Windows can capture an app's sound on its own.
    pub audio: bool,
}

/// MONITORINFOF_PRIMARY.
const PRIMARY: u32 = 1;
/// PW_RENDERFULLCONTENT: also draws windows that render with DirectX.
const RENDER_FULL_CONTENT: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(2);
/// Pictures still missing after this are left out rather than holding up
/// the list; a window that does not answer would otherwise stall it.
const THUMBNAIL_WAIT: Duration = Duration::from_millis(1500);
const THUMBNAIL_THREADS: usize = 8;
const JPEG_QUALITY: u8 = 70;
/// Capturing one app's sound (process loopback) arrived in Windows 10 2004,
/// build 19041, though Microsoft documents it from 20348 (Windows Server
/// 2022). On a build that turns the activation down, the share goes on
/// without sound and the app says so (see audio::Audio::start).
const PROCESS_LOOPBACK_BUILD: u32 = 19041;

/// A source as picked, from its id.
#[derive(Clone, Copy, Debug)]
pub enum Target {
    Screen(HMONITOR),
    Window(HWND),
}

// SAFETY: monitor and window handles are plain identifiers, valid from any
// thread.
unsafe impl Send for Target {}

impl Target {
    /// The target behind an id from `list`, if it can still be shared.
    pub fn parse(id: &str) -> Option<Self> {
        let (kind, handle) = id.split_once(':')?;
        let handle = handle.parse::<usize>().ok()? as *mut c_void;
        match kind {
            "screen" => {
                let monitor = HMONITOR(handle);
                monitors().into_iter().any(|(known, _)| known == monitor).then_some(Self::Screen(monitor))
            }
            "window" => {
                let window = HWND(handle);
                shareable(window).then_some(Self::Window(window))
            }
            _ => None,
        }
    }

    /// The process that owns a window.
    pub fn process(self) -> Option<u32> {
        match self {
            Self::Window(window) => window_process(window),
            Self::Screen(_) => None,
        }
    }
}

pub fn audio_supported() -> bool {
    windows_build() >= PROCESS_LOOPBACK_BUILD
}

fn windows_build() -> u32 {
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
        size: std::mem::size_of::<OsVersionInfo>() as u32,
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

/// What to take a picture of. Window handles travel between threads as
/// numbers.
enum Shot {
    Screen(RECT),
    Window(usize),
}

/// Lists the screens, then the windows from front to back.
pub fn list() -> Sources {
    let mut sources = Vec::new();
    let mut shots = Vec::new();

    let mut screens = monitors();
    // The main screen first, then left to right as they are arranged.
    screens.sort_by_key(|(_, info)| (info.monitorInfo.dwFlags & PRIMARY == 0, info.monitorInfo.rcMonitor.left));
    for (index, (monitor, info)) in screens.iter().enumerate() {
        let area = info.monitorInfo.rcMonitor;
        let (width, height) = (area.right - area.left, area.bottom - area.top);
        let main = if info.monitorInfo.dwFlags & PRIMARY != 0 { " · Main" } else { "" };
        sources.push(Source {
            id: format!("screen:{}", monitor.0 as usize),
            kind: Kind::Screen,
            name: format!("Screen {}", index + 1),
            detail: format!("{width} × {height}{main}"),
            thumbnail: None,
        });
        shots.push(Shot::Screen(area));
    }

    let mut apps = HashMap::new();
    for window in windows() {
        let Some(process) = window_process(window) else { continue };
        let detail = apps.entry(process).or_insert_with(|| app_name(process)).clone();
        sources.push(Source {
            id: format!("window:{}", window.0 as usize),
            kind: Kind::Window,
            name: window_title(window),
            detail,
            thumbnail: None,
        });
        shots.push(Shot::Window(window.0 as usize));
    }

    // Pictures are taken on a few threads at once; GDI handles belong to the
    // thread that made them, so each picture is made start to finish on one.
    let threads = THUMBNAIL_THREADS.min(shots.len());
    let jobs: Arc<Mutex<VecDeque<(usize, Shot)>>> = Arc::new(Mutex::new(shots.into_iter().enumerate().collect()));
    let (done, results) = mpsc::channel();
    for _ in 0..threads {
        let (jobs, done) = (jobs.clone(), done.clone());
        std::thread::spawn(move || {
            loop {
                let Some((index, shot)) = jobs.lock().ok().and_then(|mut jobs| jobs.pop_front()) else {
                    return;
                };
                let picture = match shot {
                    Shot::Screen(area) => screen_thumbnail(area),
                    Shot::Window(window) => window_thumbnail(HWND(window as *mut c_void)),
                };
                if done.send((index, picture)).is_err() {
                    return;
                }
            }
        });
    }
    drop(done);
    let deadline = Instant::now() + THUMBNAIL_WAIT;
    while let Ok((index, picture)) = results.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        sources[index].thumbnail = picture.map(|jpeg| base64::engine::general_purpose::STANDARD.encode(jpeg));
    }
    // Late pictures are dropped: the threads stop once their window answers.
    jobs.lock().map(|mut jobs| jobs.clear()).ok();

    Sources { sources, audio: audio_supported() }
}

fn monitors() -> Vec<(HMONITOR, MONITORINFOEXW)> {
    unsafe extern "system" fn add(monitor: HMONITOR, _: HDC, _: *mut RECT, found: LPARAM) -> BOOL {
        // SAFETY: `found` is the Vec passed to EnumDisplayMonitors below,
        // alive for the whole call.
        let found = unsafe { &mut *(found.0 as *mut Vec<HMONITOR>) };
        found.push(monitor);
        TRUE
    }
    let mut found: Vec<HMONITOR> = Vec::new();
    // SAFETY: the callback only runs during the call and gets `found`.
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(add), LPARAM(&mut found as *mut _ as isize)) };
    found
        .into_iter()
        .filter_map(|monitor| {
            let mut info = MONITORINFOEXW::default();
            info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
            // SAFETY: `info` is a MONITORINFOEXW with its size set, which
            // GetMonitorInfoW accepts in place of a MONITORINFO.
            let known = unsafe { GetMonitorInfoW(monitor, &mut info as *mut MONITORINFOEXW as *mut MONITORINFO) };
            known.as_bool().then_some((monitor, info))
        })
        .collect()
}

/// Top-level windows a person would recognise, front to back.
fn windows() -> Vec<HWND> {
    unsafe extern "system" fn add(window: HWND, found: LPARAM) -> BOOL {
        // SAFETY: `found` is the Vec passed to EnumWindows below.
        let found = unsafe { &mut *(found.0 as *mut Vec<HWND>) };
        if shareable(window) {
            found.push(window);
        }
        TRUE
    }
    let mut found: Vec<HWND> = Vec::new();
    // SAFETY: the callback only runs during the call and gets `found`.
    let _ = unsafe { EnumWindows(Some(add), LPARAM(&mut found as *mut _ as isize)) };
    found
}

/// A visible, titled app window of another process. Minimised windows are
/// left out: Windows Graphics Capture sends no frames for them. So are
/// windows that asked not to be captured (SetWindowDisplayAffinity).
fn shareable(window: HWND) -> bool {
    // SAFETY: these calls only read the state of a window handle, and
    // fail safely for one that has gone.
    unsafe {
        if !IsWindow(Some(window)).as_bool() || !IsWindowVisible(window).as_bool() || IsIconic(window).as_bool() {
            return false;
        }
        let style = GetWindowLongW(window, GWL_EXSTYLE) as u32;
        if style & WS_EX_TOOLWINDOW.0 != 0 && style & WS_EX_APPWINDOW.0 == 0 {
            return false;
        }
        // Cloaked windows are on another virtual desktop or are suspended
        // Store apps: present but not on screen.
        let mut cloaked = 0u32;
        let cloaked_known = DwmGetWindowAttribute(
            window,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut c_void,
            std::mem::size_of::<u32>() as u32,
        );
        if cloaked_known.is_ok() && cloaked != 0 {
            return false;
        }
        let mut rect = RECT::default();
        if GetWindowRect(window, &mut rect).is_err() || rect.right <= rect.left || rect.bottom <= rect.top {
            return false;
        }
        let mut affinity = 0u32;
        if GetWindowDisplayAffinity(window, &mut affinity).is_err() || affinity != WDA_NONE.0 {
            return false;
        }
    }
    let mut class = [0u16; 32];
    // SAFETY: the buffer's length is passed with it.
    let length = unsafe { GetClassNameW(window, &mut class) };
    // The desktop itself is a window called Program Manager.
    if String::from_utf16_lossy(&class[..length.max(0) as usize]) == "Progman" {
        return false;
    }
    window_process(window).is_some_and(|process| process != std::process::id()) && !window_title(window).is_empty()
}

fn window_process(window: HWND) -> Option<u32> {
    let mut process = 0u32;
    // SAFETY: `process` outlives the call.
    unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
    (process != 0).then_some(process)
}

fn window_title(window: HWND) -> String {
    let mut title = [0u16; 512];
    // SAFETY: the buffer's length is passed with it.
    let length = unsafe { GetWindowTextW(window, &mut title) };
    String::from_utf16_lossy(&title[..length.max(0) as usize]).trim().to_string()
}

/// The app's name from its file description ("Google Chrome"), else its
/// file name.
fn app_name(process: u32) -> String {
    let Some(path) = process_path(process) else {
        return String::new();
    };
    file_description(&path).unwrap_or_else(|| {
        let name = String::from_utf16_lossy(&path[..path.len() - 1]);
        let file = name.rsplit('\\').next().unwrap_or(&name);
        file.strip_suffix(".exe").or_else(|| file.strip_suffix(".EXE")).unwrap_or(file).to_string()
    })
}

/// The process's executable as a NUL-terminated wide string.
fn process_path(process: u32) -> Option<Vec<u16>> {
    // SAFETY: the handle is closed below; the buffer's length is passed in
    // `length`, which receives the length written.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process).ok()?;
        let mut path = vec![0u16; 1024];
        let mut length = path.len() as u32;
        let named = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut length);
        let _ = CloseHandle(handle);
        named.ok()?;
        path.truncate(length as usize);
        path.push(0);
        Some(path)
    }
}

fn file_description(path: &[u16]) -> Option<String> {
    let path = PCWSTR(path.as_ptr());
    // SAFETY: `path` is NUL-terminated; `data` is sized as the first call
    // says, and the pointers VerQueryValueW returns point into `data`, which
    // outlives their use.
    unsafe {
        let size = GetFileVersionInfoSizeW(path, None);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(path, None, size, data.as_mut_ptr() as *mut c_void).ok()?;
        let block = data.as_ptr() as *const c_void;

        let mut value: *mut c_void = std::ptr::null_mut();
        let mut length = 0u32;
        let query = |name: &str, value: &mut *mut c_void, length: &mut u32| {
            let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
            VerQueryValueW(block, PCWSTR(name.as_ptr()), value, length).as_bool() && *length > 0
        };
        // The first language listed; most apps list exactly one.
        let language = if query("\\VarFileInfo\\Translation", &mut value, &mut length) && length >= 4 {
            // `data` is a byte buffer, so the u16s in it may be unaligned.
            let pair = value as *const u16;
            format!("{:04x}{:04x}", pair.read_unaligned(), pair.add(1).read_unaligned())
        } else {
            "040904b0".to_string()
        };
        if !query(&format!("\\StringFileInfo\\{language}\\FileDescription"), &mut value, &mut length) {
            return None;
        }
        let text: Vec<u16> = (0..length as usize).map(|at| (value as *const u16).add(at).read_unaligned()).collect();
        let text = String::from_utf16_lossy(&text);
        let text = text.trim_end_matches('\0').trim();
        (!text.is_empty()).then(|| text.to_string())
    }
}

fn screen_thumbnail(area: RECT) -> Option<Vec<u8>> {
    let size = ((area.right - area.left) as u32, (area.bottom - area.top) as u32);
    // SAFETY: the screen DC is released before returning.
    unsafe {
        let screen = GetDC(None);
        let picture = shrink(screen, (area.left, area.top), size);
        ReleaseDC(None, screen);
        picture
    }
}

fn window_thumbnail(window: HWND) -> Option<Vec<u8>> {
    // SAFETY: every GDI object made here is deleted before returning, and a
    // window that went away makes the calls fail rather than misbehave.
    unsafe {
        if IsHungAppWindow(window).as_bool() {
            return None;
        }
        let mut outer = RECT::default();
        GetWindowRect(window, &mut outer).ok()?;
        // The visible frame, without the invisible resize borders.
        let mut frame = outer;
        let _ = DwmGetWindowAttribute(
            window,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut frame as *mut RECT as *mut c_void,
            std::mem::size_of::<RECT>() as u32,
        );
        let (width, height) = (outer.right - outer.left, outer.bottom - outer.top);
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, width, height);
        let previous = SelectObject(memory, HGDIOBJ(bitmap.0));
        let printed = PrintWindow(window, memory, RENDER_FULL_CONTENT).as_bool();
        let picture = printed
            .then(|| {
                let origin = (frame.left - outer.left, frame.top - outer.top);
                let size = ((frame.right - frame.left) as u32, (frame.bottom - frame.top) as u32);
                shrink(memory, origin, size)
            })
            .flatten();
        SelectObject(memory, previous);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
        picture
    }
}

/// Scales part of a DC down to thumbnail size and encodes it as JPEG.
///
/// # Safety
/// `source` must be a valid DC for the duration of the call.
unsafe fn shrink(source: HDC, origin: (i32, i32), size: (u32, u32)) -> Option<Vec<u8>> {
    if size.0 == 0 || size.1 == 0 {
        return None;
    }
    let (width, height) = thumbnail_size(size);
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            // Negative: rows run top to bottom.
            biHeight: -(height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY (whole block): the DIB section and DC are deleted before
    // returning; `bits` points at width × height × 4 bytes while the DIB
    // section exists.
    unsafe {
        let target = CreateCompatibleDC(Some(source));
        let mut bits: *mut c_void = std::ptr::null_mut();
        let Ok(bitmap) = CreateDIBSection(Some(target), &info, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(target);
            return None;
        };
        let previous = SelectObject(target, HGDIOBJ(bitmap.0));
        SetStretchBltMode(target, HALFTONE);
        let _ = SetBrushOrgEx(target, 0, 0, None);
        // Without CAPTUREBLT: it makes the pointer flicker on every picture,
        // and only adds layered windows, which the share itself shows.
        let drawn = StretchBlt(
            target,
            0,
            0,
            width as i32,
            height as i32,
            Some(source),
            origin.0,
            origin.1,
            size.0 as i32,
            size.1 as i32,
            SRCCOPY,
        )
        .as_bool();
        let picture = (drawn && !bits.is_null()).then(|| {
            let pixels = std::slice::from_raw_parts(bits as *const u8, width as usize * height as usize * 4);
            let mut jpeg = Vec::new();
            jpeg_encoder::Encoder::new(&mut jpeg, JPEG_QUALITY)
                .encode(pixels, width as u16, height as u16, jpeg_encoder::ColorType::Bgra)
                .ok()
                .map(|()| jpeg)
        });
        SelectObject(target, previous);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(target);
        picture.flatten()
    }
}
