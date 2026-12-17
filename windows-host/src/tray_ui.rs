use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Gdi::{
    CreateFontIndirectW, CreateSolidBrush, DeleteObject, DrawTextW, FillRect, FrameRect,
    InvalidateRect, SetBkColor, SetBkMode, SetTextColor, DT_CENTER, DT_SINGLELINE, DT_VCENTER,
    HBRUSH, HDC, HFONT, HGDIOBJ, LOGFONTW, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ,
};
use windows::Win32::UI::Controls::DRAWITEMSTRUCT;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CheckMenuItem, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu,
    DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, GetSystemMetrics, GetWindowTextW,
    LoadCursorW, LoadIconW, PostQuitMessage, RegisterClassW, SendMessageW, SetForegroundWindow,
    SetTimer, SetWindowTextW, ShowWindow, TrackPopupMenu, TranslateMessage, CS_HREDRAW, CS_VREDRAW,
    HICON, HMENU, IDC_ARROW, IDI_APPLICATION, MF_BYCOMMAND, MF_CHECKED, MF_SEPARATOR, MF_STRING,
    MF_UNCHECKED, MSG, SM_CXSCREEN, SM_CYSCREEN, SW_HIDE, SW_RESTORE, SW_SHOW, TPM_BOTTOMALIGN,
    TPM_LEFTALIGN, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CLOSE, WM_COMMAND, WM_CREATE,
    WM_CTLCOLORBTN, WM_CTLCOLOREDIT, WM_CTLCOLORSTATIC, WM_DESTROY, WM_DRAWITEM,
    WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_RBUTTONUP, WM_SETFONT, WM_SETICON, WM_TIMER, WNDCLASSW,
    WS_BORDER, WS_CAPTION, WS_CHILD, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU, WS_VISIBLE,
    WS_VSCROLL,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const WM_TRAYICON: u32 = WM_APP + 1;

const ID_TRAY_OPEN: usize = 1001;
const ID_TRAY_AUTOSTART: usize = 1002;
const ID_TRAY_EXIT: usize = 1003;

const ID_LBL_TITLE: usize = 2001;
const ID_BTN_TRAY: usize = 2002;
const ID_LBL_STATUS: usize = 2003;
const ID_LBL_USB: usize = 2004;
const ID_BTN_ENABLE_USB: usize = 2005;
const ID_LBL_WIFI: usize = 2006;
const ID_BTN_COPY_IP: usize = 2007;
const ID_LBL_VFR: usize = 2008;
const ID_BTN_FPS30: usize = 2009;
const ID_BTN_FPS45: usize = 2010;
const ID_BTN_FPS60: usize = 2011;
const ID_CHK_AUTOSTART: usize = 2012;
const ID_LBL_LOGS: usize = 2013;
const ID_BTN_CLEAR: usize = 2014;
const ID_EDIT_LOGS: usize = 2015;

const BS_OWNERDRAW_STYLE: u32 = 0x000B;
const ES_MULTILINE_STYLE: u32 = 0x0004;
const ES_AUTOVSCROLL_STYLE: u32 = 0x0040;
const ES_READONLY_STYLE: u32 = 0x0800;
const EM_SETSEL_MSG: u32 = 0x00B1;
const EM_SCROLLCARET_MSG: u32 = 0x00B7;

// RGB color constants matching the minimalist moss-green aesthetic
const COL_CANVAS: u32 = 0x0013_1711; // #111713
const COL_EDIT_BG: u32 = 0x000F_120D; // #0D120F
const COL_BTN_NORMAL: u32 = 0x0022_291E; // #1E2922
const COL_BTN_PRESSED: u32 = 0x0039_4531; // #314539
const COL_BTN_ACCENT: u32 = 0x004B_6935; // #35694B
const COL_BORDER_NORMAL: u32 = 0x003B_4733; // #33473B
const COL_BORDER_ACCENT: u32 = 0x0070_9A52; // #529A70

const TXT_WHITE: COLORREF = COLORREF(0x00EF_F2EE); // #EEF2EF
const TXT_MINT: COLORREF = COLORREF(0x00B0_E38F); // #8FE3B0
const TXT_AMBER: COLORREF = COLORREF(0x006B_C0F2); // #F2C06B

struct SharedUiState {
    status_text: String,
    usb_text: String,
    wifi_text: String,
    wifi_ip_only: String,
    logs: VecDeque<String>,
    logs_dirty: bool,
    status_dirty: bool,
    fps_dirty: bool,
    autostart_checked: bool,
    tray_tip_shown: bool,
    target_fps: Arc<AtomicU8>,
    on_adb_click: Option<Box<dyn Fn() + Send + Sync>>,
}

static UI_STATE: OnceLock<Mutex<SharedUiState>> = OnceLock::new();

fn ui_state() -> &'static Mutex<SharedUiState> {
    UI_STATE.get_or_init(|| {
        Mutex::new(SharedUiState {
            status_text: "Standby — Virtual display off (0 MB VRAM)".to_string(),
            usb_text: "USB (ADB): 127.0.0.1:29500".to_string(),
            wifi_text: "Wi-Fi LAN: detecting...".to_string(),
            wifi_ip_only: "127.0.0.1:29500".to_string(),
            logs: VecDeque::with_capacity(220),
            logs_dirty: true,
            status_dirty: true,
            fps_dirty: true,
            autostart_checked: is_autostart_enabled(),
            tray_tip_shown: false,
            target_fps: Arc::new(AtomicU8::new(45)),
            on_adb_click: None,
        })
    })
}

pub fn init_shared_state(target_fps: Arc<AtomicU8>, adb_cb: Box<dyn Fn() + Send + Sync>) {
    if let Ok(mut st) = ui_state().lock() {
        st.target_fps = target_fps;
        st.on_adb_click = Some(adb_cb);
    }
}

pub fn set_status(status: &str) {
    if let Ok(mut st) = ui_state().lock() {
        st.status_text = status.to_string();
        st.status_dirty = true;
    }
}

pub fn set_network_info(info: &str) {
    if let Ok(mut st) = ui_state().lock() {
        if let Some(pos) = info.find("Wi-Fi:") {
            let part = info[pos + 6..].trim();
            st.wifi_text = format!("Wi-Fi LAN: {}", part);
            st.wifi_ip_only = part.to_string();
        } else {
            st.wifi_text = format!("Wi-Fi LAN: {}", info);
            st.wifi_ip_only = info.to_string();
        }
        st.status_dirty = true;
    }
}

pub fn notify_fps_changed() {
    if let Ok(mut st) = ui_state().lock() {
        st.fps_dirty = true;
    }
}

pub fn push_log(msg: &str) {
    if let Ok(mut st) = ui_state().lock() {
        if st.logs.len() >= 180 {
            st.logs.pop_front();
        }
        st.logs.push_back(msg.to_string());
        st.logs_dirty = true;
    }
}

struct GdiHandles {
    bg_brush: HBRUSH,
    edit_brush: HBRUSH,
    btn_normal_brush: HBRUSH,
    btn_pressed_brush: HBRUSH,
    btn_accent_brush: HBRUSH,
    border_normal_brush: HBRUSH,
    border_accent_brush: HBRUSH,
    font_title: HFONT,
    font_ui: HFONT,
    font_bold: HFONT,
    font_mono: HFONT,
    app_icon: HICON,
    hwnd_status: HWND,
    hwnd_usb: HWND,
    hwnd_wifi: HWND,
    hwnd_autostart: HWND,
    hwnd_btn_30: HWND,
    hwnd_btn_45: HWND,
    hwnd_btn_60: HWND,
    hwnd_edit_logs: HWND,
}

thread_local! {
    static GDI: RefCell<Option<GdiHandles>> = const { RefCell::new(None) };
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

fn make_font(face: &str, height: i32, weight: i32) -> HFONT {
    let mut lf = LOGFONTW::default();
    lf.lfHeight = height;
    lf.lfWeight = weight;
    let wide = to_wide(face);
    let copy_len = wide.len().min(lf.lfFaceName.len());
    lf.lfFaceName[..copy_len].copy_from_slice(&wide[..copy_len]);
    unsafe { CreateFontIndirectW(&lf) }
}

fn copy_to_clipboard(text: &str) {
    let _ = Command::new("powershell")
        .args([
            "-NoProfile",
            "-Command",
            &format!("Set-Clipboard -Value '{}'", text),
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}

pub fn run_window_and_tray(start_hidden: bool) -> anyhow::Result<()> {
    unsafe {
        let hmod = GetModuleHandleW(None)?;
        let hinst = HINSTANCE(hmod.0);

        // Load Frieren Staff icon embedded via build.rs winresource (Resource ID 1)
        let app_icon = LoadIconW(hinst, PCWSTR(1 as _))
            .unwrap_or_else(|_| LoadIconW(None, IDI_APPLICATION).unwrap_or_default());

        let bg_brush = CreateSolidBrush(COLORREF(COL_CANVAS));
        let class_name = w!("KokoDisplayHostWindowClass");
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst,
            hIcon: app_icon,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hbrBackground: bg_brush,
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&wc);

        let win_w = 560;
        let win_h = 490;
        let sx = GetSystemMetrics(SM_CXSCREEN);
        let sy = GetSystemMetrics(SM_CYSCREEN);
        let pos_x = ((sx - win_w) / 2).max(40);
        let pos_y = ((sy - win_h) / 2).max(40);

        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class_name,
            w!("KokoDisplay Host — Virtual Display"),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
            pos_x,
            pos_y,
            win_w,
            win_h,
            None,
            None,
            hinst,
            None,
        )?;

        SendMessageW(hwnd, WM_SETICON, WPARAM(0), LPARAM(app_icon.0 as isize));
        SendMessageW(hwnd, WM_SETICON, WPARAM(1), LPARAM(app_icon.0 as isize));

        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const i32 as *const _,
            4,
        );

        GDI.with(|cell| {
            if let Some(ref mut g) = *cell.borrow_mut() {
                g.app_icon = app_icon;
            }
        });

        add_tray_icon(hwnd, app_icon);

        if start_hidden {
            let _ = ShowWindow(hwnd, SW_HIDE);
        } else {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}

unsafe fn add_tray_icon(hwnd: HWND, icon: HICON) {
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: WM_TRAYICON,
        hIcon: icon,
        ..Default::default()
    };
    let tip = to_wide("KokoDisplay Host — Ready for Android Tablet");
    let n = tip.len().min(nid.szTip.len());
    nid.szTip[..n].copy_from_slice(&tip[..n]);
    let _ = Shell_NotifyIconW(NIM_ADD, &nid);
}

unsafe fn show_tray_balloon_once(hwnd: HWND) {
    let already_shown = ui_state()
        .lock()
        .map(|mut s| {
            let prev = s.tray_tip_shown;
            s.tray_tip_shown = true;
            prev
        })
        .unwrap_or(true);
    if already_shown {
        return;
    }
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_INFO,
        dwInfoFlags: NIIF_INFO,
        ..Default::default()
    };
    let title = to_wide("KokoDisplay Host");
    let body = to_wide("Minimized to system tray. Secondary virtual screen turns on automatically upon tablet connection.");
    let tn = title.len().min(nid.szInfoTitle.len());
    nid.szInfoTitle[..tn].copy_from_slice(&title[..tn]);
    let bn = body.len().min(nid.szInfo.len());
    nid.szInfo[..bn].copy_from_slice(&body[..bn]);
    let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
}

unsafe fn remove_tray_icon(hwnd: HWND) {
    let nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        ..Default::default()
    };
    let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
}

unsafe fn create_child(
    parent: HWND,
    class: PCWSTR,
    text: &str,
    style: WINDOW_STYLE,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    id: usize,
    font: HFONT,
) -> HWND {
    let wide = to_wide(text);
    let ctrl = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        class,
        PCWSTR(wide.as_ptr()),
        style,
        x,
        y,
        w,
        h,
        parent,
        HMENU(id as *mut core::ffi::c_void),
        None,
        None,
    )
    .unwrap_or_default();
    SendMessageW(ctrl, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
    ctrl
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CREATE => {
            let font_title = make_font("Segoe UI", -18, 700);
            let font_ui = make_font("Segoe UI", -13, 400);
            let font_bold = make_font("Segoe UI", -13, 600);
            let font_mono = make_font("Consolas", -12, 400);

            // 1. Header: Title + Tray button
            let _lbl_title = create_child(
                hwnd,
                w!("STATIC"),
                "KokoDisplay Host",
                WS_CHILD | WS_VISIBLE,
                20,
                16,
                240,
                28,
                ID_LBL_TITLE,
                font_title,
            );
            let _btn_tray = create_child(
                hwnd,
                w!("BUTTON"),
                "Tray",
                WINDOW_STYLE((WS_CHILD | WS_VISIBLE).0 | BS_OWNERDRAW_STYLE),
                440,
                14,
                80,
                30,
                ID_BTN_TRAY,
                font_bold,
            );

            // 2. Status line
            let hwnd_status = create_child(
                hwnd,
                w!("STATIC"),
                "Standby — Virtual display off (0 MB VRAM)",
                WS_CHILD | WS_VISIBLE,
                20,
                52,
                500,
                22,
                ID_LBL_STATUS,
                font_ui,
            );

            // 3. USB Card
            let hwnd_usb = create_child(
                hwnd,
                w!("STATIC"),
                "USB (ADB): 127.0.0.1:29500",
                WS_CHILD | WS_VISIBLE,
                20,
                82,
                230,
                20,
                ID_LBL_USB,
                font_ui,
            );
            let _btn_enable_usb = create_child(
                hwnd,
                w!("BUTTON"),
                "Enable USB",
                WINDOW_STYLE((WS_CHILD | WS_VISIBLE).0 | BS_OWNERDRAW_STYLE),
                20,
                106,
                100,
                30,
                ID_BTN_ENABLE_USB,
                font_bold,
            );

            // 4. Wi-Fi Card
            let hwnd_wifi = create_child(
                hwnd,
                w!("STATIC"),
                "Wi-Fi LAN: detecting...",
                WS_CHILD | WS_VISIBLE,
                270,
                82,
                250,
                20,
                ID_LBL_WIFI,
                font_ui,
            );
            let _btn_copy_ip = create_child(
                hwnd,
                w!("BUTTON"),
                "Copy IP",
                WINDOW_STYLE((WS_CHILD | WS_VISIBLE).0 | BS_OWNERDRAW_STYLE),
                270,
                106,
                90,
                30,
                ID_BTN_COPY_IP,
                font_bold,
            );

            // 5. VFR Limit row
            let _lbl_vfr = create_child(
                hwnd,
                w!("STATIC"),
                "VFR Limit",
                WS_CHILD | WS_VISIBLE,
                20,
                154,
                100,
                24,
                ID_LBL_VFR,
                font_ui,
            );
            let hwnd_btn_30 = create_child(
                hwnd,
                w!("BUTTON"),
                "30 FPS",
                WINDOW_STYLE((WS_CHILD | WS_VISIBLE).0 | BS_OWNERDRAW_STYLE),
                290,
                150,
                70,
                30,
                ID_BTN_FPS30,
                font_bold,
            );
            let hwnd_btn_45 = create_child(
                hwnd,
                w!("BUTTON"),
                "45 FPS",
                WINDOW_STYLE((WS_CHILD | WS_VISIBLE).0 | BS_OWNERDRAW_STYLE),
                370,
                150,
                70,
                30,
                ID_BTN_FPS45,
                font_bold,
            );
            let hwnd_btn_60 = create_child(
                hwnd,
                w!("BUTTON"),
                "60 FPS",
                WINDOW_STYLE((WS_CHILD | WS_VISIBLE).0 | BS_OWNERDRAW_STYLE),
                450,
                150,
                70,
                30,
                ID_BTN_FPS60,
                font_bold,
            );

            // 6. Launch with Windows toggle.
            // This used to be a native BS_AUTOCHECKBOX control. Native checkboxes draw
            // their check-square glyph using the system theme's own colors (normally a
            // light gray/white box), which can't be recolored from here and clashed badly
            // against the app's dark moss-green palette — that mismatch was a big part of
            // why the window looked "ugly" next to the custom-painted buttons. It's now a
            // fully owner-drawn toggle, painted the same way as every other button here,
            // so it matches the rest of the UI. Checked state lives in UI_STATE instead of
            // the native BM_GETCHECK/BM_SETCHECK messages.
            let hwnd_autostart = create_child(
                hwnd,
                w!("BUTTON"),
                "Launch with Windows (start minimized in tray)",
                WINDOW_STYLE((WS_CHILD | WS_VISIBLE).0 | BS_OWNERDRAW_STYLE),
                20,
                196,
                380,
                24,
                ID_CHK_AUTOSTART,
                font_ui,
            );

            // 7. Recent activity header + Clear button
            let _lbl_logs = create_child(
                hwnd,
                w!("STATIC"),
                "Recent activity",
                WS_CHILD | WS_VISIBLE,
                20,
                236,
                160,
                20,
                ID_LBL_LOGS,
                font_ui,
            );
            let _btn_clear = create_child(
                hwnd,
                w!("BUTTON"),
                "Clear",
                WINDOW_STYLE((WS_CHILD | WS_VISIBLE).0 | BS_OWNERDRAW_STYLE),
                450,
                230,
                70,
                26,
                ID_BTN_CLEAR,
                font_ui,
            );

            // 8. Log edit box
            let hwnd_edit_logs = create_child(
                hwnd,
                w!("EDIT"),
                "",
                WINDOW_STYLE(
                    (WS_CHILD | WS_VISIBLE | WS_BORDER).0
                        | ES_MULTILINE_STYLE
                        | ES_READONLY_STYLE
                        | ES_AUTOVSCROLL_STYLE
                        | WS_VSCROLL.0,
                ),
                20,
                260,
                500,
                165,
                ID_EDIT_LOGS,
                font_mono,
            );

            let bg_brush = CreateSolidBrush(COLORREF(COL_CANVAS));
            let edit_brush = CreateSolidBrush(COLORREF(COL_EDIT_BG));
            let btn_normal_brush = CreateSolidBrush(COLORREF(COL_BTN_NORMAL));
            let btn_pressed_brush = CreateSolidBrush(COLORREF(COL_BTN_PRESSED));
            let btn_accent_brush = CreateSolidBrush(COLORREF(COL_BTN_ACCENT));
            let border_normal_brush = CreateSolidBrush(COLORREF(COL_BORDER_NORMAL));
            let border_accent_brush = CreateSolidBrush(COLORREF(COL_BORDER_ACCENT));

            GDI.with(|cell| {
                *cell.borrow_mut() = Some(GdiHandles {
                    bg_brush,
                    edit_brush,
                    btn_normal_brush,
                    btn_pressed_brush,
                    btn_accent_brush,
                    border_normal_brush,
                    border_accent_brush,
                    font_title,
                    font_ui,
                    font_bold,
                    font_mono,
                    app_icon: HICON::default(),
                    hwnd_status,
                    hwnd_usb,
                    hwnd_wifi,
                    hwnd_autostart,
                    hwnd_btn_30,
                    hwnd_btn_45,
                    hwnd_btn_60,
                    hwnd_edit_logs,
                });
            });

            sync_ui_from_shared();
            SetTimer(hwnd, 1, 200, None);
            LRESULT(0)
        }

        WM_TIMER => {
            sync_ui_from_shared();
            LRESULT(0)
        }

        WM_CTLCOLORSTATIC => {
            let hdc = HDC(wparam.0 as *mut core::ffi::c_void);
            let ctl_hwnd = HWND(lparam.0 as *mut core::ffi::c_void);

            GDI.with(|cell| {
                if let Some(ref g) = *cell.borrow() {
                    let is_status = ctl_hwnd == g.hwnd_status;
                    let text_col = if is_status {
                        let st_text = ui_state().lock().map(|s| s.status_text.clone()).unwrap_or_default();
                        if st_text.contains("Error") {
                            TXT_AMBER
                        } else if st_text.contains("Connected") {
                            TXT_MINT
                        } else {
                            TXT_WHITE
                        }
                    } else {
                        TXT_WHITE
                    };
                    SetTextColor(hdc, text_col);
                    SetBkMode(hdc, TRANSPARENT);
                }
            });

            let brush_ptr = GDI.with(|cell| {
                cell.borrow()
                    .as_ref()
                    .map(|g| g.bg_brush.0 as isize)
                    .unwrap_or(0)
            });
            LRESULT(brush_ptr)
        }

        WM_CTLCOLOREDIT => {
            let hdc = HDC(wparam.0 as *mut core::ffi::c_void);
            SetTextColor(hdc, TXT_MINT);
            SetBkColor(hdc, COLORREF(COL_EDIT_BG));
            let brush_ptr = GDI.with(|cell| {
                cell.borrow()
                    .as_ref()
                    .map(|g| g.edit_brush.0 as isize)
                    .unwrap_or(0)
            });
            LRESULT(brush_ptr)
        }

        WM_CTLCOLORBTN => {
            let brush_ptr = GDI.with(|cell| {
                cell.borrow()
                    .as_ref()
                    .map(|g| g.bg_brush.0 as isize)
                    .unwrap_or(0)
            });
            LRESULT(brush_ptr)
        }

        WM_DRAWITEM => {
            let dis = &*(lparam.0 as *const DRAWITEMSTRUCT);
            GDI.with(|cell| {
                if let Some(ref g) = *cell.borrow() {
                    if dis.CtlID == ID_CHK_AUTOSTART as u32 {
                        // Owner-drawn toggle row: paint the window's own canvas behind it
                        // (so it blends in instead of looking like a button), then a small
                        // check-box square on the left, then the label to its right.
                        FillRect(dis.hDC, &dis.rcItem, g.bg_brush);

                        let checked = ui_state().lock().map(|s| s.autostart_checked).unwrap_or(false);
                        let box_size = dis.rcItem.bottom - dis.rcItem.top - 6;
                        let box_top = dis.rcItem.top + 3;
                        let mut box_rc = dis.rcItem;
                        box_rc.left += 2;
                        box_rc.right = box_rc.left + box_size;
                        box_rc.top = box_top;
                        box_rc.bottom = box_top + box_size;

                        let box_fill = if checked { g.btn_accent_brush } else { g.btn_normal_brush };
                        let box_border = if checked { g.border_accent_brush } else { g.border_normal_brush };
                        FillRect(dis.hDC, &box_rc, box_fill);
                        FrameRect(dis.hDC, &box_rc, box_border);

                        SetBkMode(dis.hDC, TRANSPARENT);
                        if checked {
                            SetTextColor(dis.hDC, TXT_WHITE);
                            let mut mark: [u16; 2] = [0x2713, 0]; // ✓
                            let mut mark_rc = box_rc;
                            DrawTextW(
                                dis.hDC,
                                &mut mark[..1],
                                &mut mark_rc,
                                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                            );
                        }

                        let mut buf = [0u16; 128];
                        let len = GetWindowTextW(dis.hwndItem, &mut buf).max(0) as usize;
                        let mut label_rc = dis.rcItem;
                        label_rc.left = box_rc.right + 10;
                        SetTextColor(dis.hDC, TXT_WHITE);
                        DrawTextW(
                            dis.hDC,
                            &mut buf[..len],
                            &mut label_rc,
                            DT_VCENTER | DT_SINGLELINE,
                        );
                        return;
                    }

                    let pressed = (dis.itemState.0 & 0x0001) != 0;
                    let cur_fps = ui_state().lock().map(|s| s.target_fps.load(Ordering::Relaxed)).unwrap_or(45);
                    let is_active_fps = (dis.CtlID == ID_BTN_FPS30 as u32 && cur_fps == 30)
                        || (dis.CtlID == ID_BTN_FPS45 as u32 && cur_fps == 45)
                        || (dis.CtlID == ID_BTN_FPS60 as u32 && cur_fps == 60);

                    let fill = if pressed {
                        g.btn_pressed_brush
                    } else if is_active_fps {
                        g.btn_accent_brush
                    } else {
                        g.btn_normal_brush
                    };

                    let border = if is_active_fps {
                        g.border_accent_brush
                    } else {
                        g.border_normal_brush
                    };

                    FillRect(dis.hDC, &dis.rcItem, fill);
                    FrameRect(dis.hDC, &dis.rcItem, border);

                    let mut buf = [0u16; 64];
                    let len = GetWindowTextW(dis.hwndItem, &mut buf).max(0) as usize;
                    let mut rc = dis.rcItem;

                    SetBkMode(dis.hDC, TRANSPARENT);
                    SetTextColor(dis.hDC, TXT_WHITE);
                    DrawTextW(
                        dis.hDC,
                        &mut buf[..len],
                        &mut rc,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                    );
                }
            });
            LRESULT(1)
        }

        WM_COMMAND => {
            let cmd_id = wparam.0 & 0xFFFF;
            match cmd_id {
                ID_BTN_TRAY => {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                    show_tray_balloon_once(hwnd);
                }

                ID_BTN_ENABLE_USB => {
                    if let Ok(st) = ui_state().lock() {
                        if let Some(ref cb) = st.on_adb_click {
                            cb();
                        }
                    }
                }

                ID_BTN_COPY_IP => {
                    let ip = ui_state()
                        .lock()
                        .map(|s| s.wifi_ip_only.clone())
                        .unwrap_or_else(|_| "127.0.0.1:29500".to_string());
                    copy_to_clipboard(&ip);
                    push_log(&format!("Copied Wi-Fi address ({}) to clipboard.", ip));
                }

                ID_BTN_FPS30 => {
                    set_fps(30);
                }

                ID_BTN_FPS45 => {
                    set_fps(45);
                }

                ID_BTN_FPS60 => {
                    set_fps(60);
                }

                ID_CHK_AUTOSTART => {
                    let current = ui_state().lock().map(|s| s.autostart_checked).unwrap_or(false);
                    let next = !current;
                    if let Err(e) = set_autostart_enabled(next) {
                        push_log(&format!("Failed updating Windows startup: {:#}", e));
                    } else {
                        if let Ok(mut st) = ui_state().lock() {
                            st.autostart_checked = next;
                        }
                        push_log(if next {
                            "Launch with Windows enabled (starts minimized in tray)."
                        } else {
                            "Launch with Windows disabled."
                        });
                        GDI.with(|cell| {
                            if let Some(ref g) = *cell.borrow() {
                                let _ = InvalidateRect(g.hwnd_autostart, None, true);
                            }
                        });
                    }
                }

                ID_TRAY_AUTOSTART => {
                    let next = !is_autostart_enabled();
                    if set_autostart_enabled(next).is_ok() {
                        if let Ok(mut st) = ui_state().lock() {
                            st.autostart_checked = next;
                        }
                        GDI.with(|cell| {
                            if let Some(ref g) = *cell.borrow() {
                                let _ = InvalidateRect(g.hwnd_autostart, None, true);
                            }
                        });
                        push_log(if next {
                            "Launch with Windows enabled."
                        } else {
                            "Launch with Windows disabled."
                        });
                    }
                }

                ID_BTN_CLEAR => {
                    if let Ok(mut st) = ui_state().lock() {
                        st.logs.clear();
                        st.logs_dirty = true;
                    }
                    sync_ui_from_shared();
                }

                ID_TRAY_OPEN => {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                    let _ = SetForegroundWindow(hwnd);
                }

                ID_TRAY_EXIT => {
                    let _ = DestroyWindow(hwnd);
                }

                _ => {}
            }
            LRESULT(0)
        }

        WM_TRAYICON => {
            let ev = (lparam.0 & 0xFFFF) as u32;
            match ev {
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                    let _ = SetForegroundWindow(hwnd);
                }
                WM_RBUTTONUP => {
                    if let Ok(menu) = CreatePopupMenu() {
                        let auto_on = is_autostart_enabled();

                        let _ = AppendMenuW(menu, MF_STRING, ID_TRAY_OPEN, w!("Open KokoDisplay"));
                        let mut auto_flag = MF_STRING;
                        if auto_on {
                            auto_flag |= MF_CHECKED;
                        } else {
                            auto_flag |= MF_UNCHECKED;
                        }
                        let _ = AppendMenuW(
                            menu,
                            auto_flag,
                            ID_TRAY_AUTOSTART,
                            w!("Launch with Windows"),
                        );
                        let checked = if auto_on { MF_CHECKED } else { MF_UNCHECKED };
                        let _ = CheckMenuItem(
                            menu,
                            ID_TRAY_AUTOSTART as u32,
                            (MF_BYCOMMAND | checked).0,
                        );
                        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                        let _ = AppendMenuW(menu, MF_STRING, ID_TRAY_EXIT, w!("Exit"));

                        let mut pt = POINT::default();
                        let _ = GetCursorPos(&mut pt);
                        let _ = SetForegroundWindow(hwnd);
                        let _ = TrackPopupMenu(
                            menu,
                            TPM_BOTTOMALIGN | TPM_LEFTALIGN,
                            pt.x,
                            pt.y,
                            0,
                            hwnd,
                            None,
                        );
                        let _ = DestroyMenu(menu);
                    }
                }
                _ => {}
            }
            LRESULT(0)
        }

        WM_CLOSE => {
            let _ = ShowWindow(hwnd, SW_HIDE);
            show_tray_balloon_once(hwnd);
            LRESULT(0)
        }

        WM_DESTROY => {
            remove_tray_icon(hwnd);
            GDI.with(|cell| {
                if let Some(g) = cell.borrow_mut().take() {
                    let _ = DeleteObject(HGDIOBJ(g.bg_brush.0));
                    let _ = DeleteObject(HGDIOBJ(g.edit_brush.0));
                    let _ = DeleteObject(HGDIOBJ(g.btn_normal_brush.0));
                    let _ = DeleteObject(HGDIOBJ(g.btn_pressed_brush.0));
                    let _ = DeleteObject(HGDIOBJ(g.btn_accent_brush.0));
                    let _ = DeleteObject(HGDIOBJ(g.border_normal_brush.0));
                    let _ = DeleteObject(HGDIOBJ(g.border_accent_brush.0));
                    let _ = DeleteObject(HGDIOBJ(g.font_title.0));
                    let _ = DeleteObject(HGDIOBJ(g.font_ui.0));
                    let _ = DeleteObject(HGDIOBJ(g.font_bold.0));
                    let _ = DeleteObject(HGDIOBJ(g.font_mono.0));
                }
            });
            PostQuitMessage(0);
            LRESULT(0)
        }

        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn set_fps(fps: u8) {
    if let Ok(mut st) = ui_state().lock() {
        st.target_fps.store(fps, Ordering::Relaxed);
        st.fps_dirty = true;
        let msg = format!("VFR cap updated to {} FPS from PC.", fps);
        if st.logs.len() >= 180 {
            st.logs.pop_front();
        }
        st.logs.push_back(msg);
        st.logs_dirty = true;
    }
    sync_ui_from_shared();
}

fn sync_ui_from_shared() {
    let snapshot = {
        let Ok(mut st) = ui_state().lock() else {
            return;
        };
        let status = if st.status_dirty {
            st.status_dirty = false;
            Some((st.status_text.clone(), st.usb_text.clone(), st.wifi_text.clone()))
        } else {
            None
        };
        let fps_changed = st.fps_dirty;
        st.fps_dirty = false;
        let logs = if st.logs_dirty {
            st.logs_dirty = false;
            Some(st.logs.iter().cloned().collect::<Vec<_>>())
        } else {
            None
        };
        (status, fps_changed, logs)
    };

    let (status_opt, fps_changed, logs_opt) = snapshot;

    GDI.with(|cell| {
        let borrow = cell.borrow();
        let Some(ref g) = *borrow else {
            return;
        };
        unsafe {
            if let Some((status, usb, wifi)) = status_opt {
                let ws = to_wide(&status);
                let _ = SetWindowTextW(g.hwnd_status, PCWSTR(ws.as_ptr()));
                let wu = to_wide(&usb);
                let _ = SetWindowTextW(g.hwnd_usb, PCWSTR(wu.as_ptr()));
                let ww = to_wide(&wifi);
                let _ = SetWindowTextW(g.hwnd_wifi, PCWSTR(ww.as_ptr()));
            }

            if fps_changed {
                let _ = InvalidateRect(g.hwnd_btn_30, None, true);
                let _ = InvalidateRect(g.hwnd_btn_45, None, true);
                let _ = InvalidateRect(g.hwnd_btn_60, None, true);
            }

            if let Some(lines) = logs_opt {
                let combined = lines.join("\r\n");
                let wide = to_wide(&combined);
                let _ = SetWindowTextW(g.hwnd_edit_logs, PCWSTR(wide.as_ptr()));
                SendMessageW(g.hwnd_edit_logs, EM_SETSEL_MSG, WPARAM(usize::MAX), LPARAM(-1));
                SendMessageW(g.hwnd_edit_logs, EM_SCROLLCARET_MSG, WPARAM(0), LPARAM(0));
            }
        }
    });
}

fn is_autostart_enabled() -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        let res = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
            0,
            KEY_READ,
            &mut hkey,
        );
        if res.is_err() {
            return false;
        }
        let exists = RegQueryValueExW(hkey, w!("KokoDisplayHost"), None, None, None, None).is_ok();
        let _ = RegCloseKey(hkey);
        exists
    }
}

fn set_autostart_enabled(enable: bool) -> anyhow::Result<()> {
    unsafe {
        let mut hkey = HKEY::default();
        let res = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
            0,
            KEY_WRITE,
            &mut hkey,
        );
        if res.is_err() {
            return Err(anyhow::anyhow!("Could not open registry Run key"));
        }
        let op_res = if enable {
            let mut path_buf = vec![0u16; 1024];
            let len = GetModuleFileNameW(None, &mut path_buf) as usize;
            let exe_path = String::from_utf16_lossy(&path_buf[..len]);
            let cmd = format!("\"{}\" --tray", exe_path);
            let wide = to_wide(&cmd);
            let bytes = std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
            RegSetValueExW(hkey, w!("KokoDisplayHost"), 0, REG_SZ, Some(bytes))
        } else {
            RegDeleteValueW(hkey, w!("KokoDisplayHost"))
        };
        let _ = RegCloseKey(hkey);
        if enable && op_res.is_err() {
            return Err(anyhow::anyhow!("Could not save startup entry"));
        }
        Ok(())
    }
}
