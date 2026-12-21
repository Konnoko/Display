use kokodisplay_protocol::VirtualNavAction;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{EnumDisplaySettingsW, DEVMODEW, ENUM_CURRENT_SETTINGS};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetAncestor, GetClassNameW, GetWindowRect, IsIconic, IsWindowVisible,
    PostMessageW, WindowFromPoint, GA_ROOT, WM_APPCOMMAND,
};

const APPCOMMAND_BROWSER_BACKWARD: usize = 1;
const APPCOMMAND_BROWSER_REFRESH: usize = 3;
const APPCOMMAND_MEDIA_PLAY_PAUSE: usize = 14;

/// Routes dedicated navigation commands (Back, Reload, Play/Pause) exclusively
/// to the topmost window residing inside the virtual display monitor without
/// calling SetForegroundWindow or disturbing focus on the primary monitor.
pub struct VirtualNavController {
    monitor_rect: RECT,
    last_touch_point: Option<POINT>,
}

struct EnumSearchCtx {
    monitor_rect: RECT,
    found_hwnd: HWND,
}

impl VirtualNavController {
    pub fn new(device_name: &str) -> Self {
        Self {
            monitor_rect: query_monitor_rect(device_name),
            last_touch_point: None,
        }
    }

    pub fn refresh_rect(&mut self, device_name: &str) {
        self.monitor_rect = query_monitor_rect(device_name);
    }

    pub fn record_touch(&mut self, x_norm: f32, y_norm: f32) {
        let w = (self.monitor_rect.right - self.monitor_rect.left) as f32;
        let h = (self.monitor_rect.bottom - self.monitor_rect.top) as f32;
        let px = self.monitor_rect.left + (x_norm.clamp(0.0, 1.0) * w) as i32;
        let py = self.monitor_rect.top + (y_norm.clamp(0.0, 1.0) * h) as i32;
        self.last_touch_point = Some(POINT { x: px, y: py });
    }

    pub fn dispatch(&self, action: VirtualNavAction) -> bool {
        let Some(target) = self.find_virtual_display_window() else {
            return false;
        };

        let app_cmd = match action {
            VirtualNavAction::Back => APPCOMMAND_BROWSER_BACKWARD,
            VirtualNavAction::Reload => APPCOMMAND_BROWSER_REFRESH,
            VirtualNavAction::PlayPause => APPCOMMAND_MEDIA_PLAY_PAUSE,
        };

        // High word of lParam carries the APPCOMMAND value. PostMessageW delivers it
        // directly to the target window's message queue with zero focus change.
        let lparam = LPARAM(((app_cmd as isize) & 0xFFFF) << 16);
        let wparam = WPARAM(target.0 as usize);

        unsafe { PostMessageW(target, WM_APPCOMMAND, wparam, lparam).is_ok() }
    }

    fn find_virtual_display_window(&self) -> Option<HWND> {
        // 1. Prefer the window under the user's most recent touch on the virtual display
        if let Some(pt) = self.last_touch_point {
            if let Some(hwnd) = self.resolve_root_on_virtual_monitor(pt) {
                return Some(hwnd);
            }
        }

        // 2. Probe the center of the virtual display
        let cx = (self.monitor_rect.left + self.monitor_rect.right) / 2;
        let cy = (self.monitor_rect.top + self.monitor_rect.bottom) / 2;
        if let Some(hwnd) = self.resolve_root_on_virtual_monitor(POINT { x: cx, y: cy }) {
            return Some(hwnd);
        }

        // 3. Fallback: enumerate Z-order top-level windows whose center sits on the virtual monitor
        let mut ctx = EnumSearchCtx {
            monitor_rect: self.monitor_rect,
            found_hwnd: HWND::default(),
        };
        unsafe {
            let _ = EnumWindows(
                Some(enum_virtual_windows_proc),
                LPARAM(&mut ctx as *mut EnumSearchCtx as isize),
            );
        }
        if !ctx.found_hwnd.0.is_null() {
            Some(ctx.found_hwnd)
        } else {
            None
        }
    }

    fn resolve_root_on_virtual_monitor(&self, pt: POINT) -> Option<HWND> {
        unsafe {
            let hit = WindowFromPoint(pt);
            if hit.0.is_null() {
                return None;
            }
            let root = GetAncestor(hit, GA_ROOT);
            let candidate = if !root.0.is_null() { root } else { hit };
            if is_valid_virtual_target(candidate, &self.monitor_rect) {
                Some(candidate)
            } else {
                None
            }
        }
    }
}

unsafe extern "system" fn enum_virtual_windows_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = &mut *(lparam.0 as *mut EnumSearchCtx);
    if is_valid_virtual_target(hwnd, &ctx.monitor_rect) {
        ctx.found_hwnd = hwnd;
        return BOOL(0); // Stop enumeration at topmost matching window
    }
    BOOL(1)
}

unsafe fn is_valid_virtual_target(hwnd: HWND, mon: &RECT) -> bool {
    if hwnd.0.is_null() || !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
        return false;
    }

    let mut class_buf = [0u16; 64];
    let len = GetClassNameW(hwnd, &mut class_buf) as usize;
    let class_name = String::from_utf16_lossy(&class_buf[..len]);
    if matches!(
        class_name.as_str(),
        "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "KokoDisplayHostWindowClass"
    ) {
        return false;
    }

    let mut rc = RECT::default();
    if GetWindowRect(hwnd, &mut rc).is_err() {
        return false;
    }
    let w = rc.right - rc.left;
    let h = rc.bottom - rc.top;
    if w < 80 || h < 80 {
        return false;
    }

    let cx = (rc.left + rc.right) / 2;
    let cy = (rc.top + rc.bottom) / 2;
    cx >= mon.left && cx <= mon.right && cy >= mon.top && cy <= mon.bottom
}

fn query_monitor_rect(device_name: &str) -> RECT {
    let wide: Vec<u16> = OsStr::new(device_name)
        .encode_wide()
        .chain(Some(0))
        .collect();
    unsafe {
        let mut dm: DEVMODEW = std::mem::zeroed();
        dm.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
        if EnumDisplaySettingsW(PCWSTR(wide.as_ptr()), ENUM_CURRENT_SETTINGS, &mut dm).as_bool() {
            let left = dm.Anonymous1.Anonymous2.dmPosition.x;
            let top = dm.Anonymous1.Anonymous2.dmPosition.y;
            return RECT {
                left,
                top,
                right: left + dm.dmPelsWidth as i32,
                bottom: top + dm.dmPelsHeight as i32,
            };
        }
    }
    RECT {
        left: 1920,
        top: 0,
        right: 1920 + 1340,
        bottom: 800,
    }
}
