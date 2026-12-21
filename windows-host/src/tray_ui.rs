use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::sync::{
    atomic::{AtomicU8, Ordering},
    Arc, Mutex, OnceLock,
};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWINDOWATTRIBUTE, DWMWA_USE_IMMERSIVE_DARK_MODE,
};
use windows::Win32::Graphics::Gdi::{
    CreateFontIndirectW, CreatePen, CreateSolidBrush, DeleteObject, DrawTextW, Ellipse, FillRect,
    RoundRect, SelectObject, SetBkColor, SetBkMode, SetTextColor, DT_CENTER, DT_SINGLELINE,
    DT_VCENTER, HBRUSH, HDC, HFONT, HGDIOBJ, HPEN, InvalidateRect, LOGFONTW, OPAQUE, PS_SOLID, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ,
};
use windows::Win32::UI::Controls::DRAWITEMSTRUCT;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CheckMenuItem, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu,
    DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, GetSystemMetrics, GetWindowRect,
    GetWindowTextW, LoadCursorW, LoadIconW, PostQuitMessage, RegisterClassW, SendMessageW,
    SetForegroundWindow, SetTimer, SetWindowPos, SetWindowTextW, ShowWindow, TrackPopupMenu,
    TranslateMessage, CS_HREDRAW, CS_VREDRAW, HICON, HMENU, IDC_ARROW, IDI_APPLICATION,
    MF_BYCOMMAND, MF_CHECKED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSG, SM_CXSCREEN, SM_CYSCREEN,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SW_HIDE, SW_RESTORE, SW_SHOW, TPM_BOTTOMALIGN,
    TPM_LEFTALIGN, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CLOSE, WM_COMMAND, WM_CREATE,
    WM_CTLCOLORBTN, WM_CTLCOLOREDIT, WM_CTLCOLORSTATIC, WM_DESTROY, WM_DRAWITEM,
    WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_RBUTTONUP, WM_SETFONT, WM_SETICON, WM_TIMER, WNDCLASSW,
    WS_CAPTION, WS_CHILD, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU, WS_VISIBLE, WS_VSCROLL,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const WM_TRAYICON: u32 = WM_APP + 1;

const DWMWA_WINDOW_CORNER_PREFERENCE: DWMWINDOWATTRIBUTE = DWMWINDOWATTRIBUTE(33);
const DWMWA_SYSTEMBACKDROP_TYPE: DWMWINDOWATTRIBUTE = DWMWINDOWATTRIBUTE(38);
const DWMWCP_ROUND: i32 = 2;
const DWMSBT_TRANSIENTWINDOW: i32 = 3; // Windows 11 Acrylic Crystal Glass backdrop

const ID_TRAY_OPEN: usize = 1001;
const ID_TRAY_AUTOSTART: usize = 1002;
const ID_TRAY_EXIT: usize = 1003;

const ID_LBL_TITLE: usize = 2001;
const ID_LBL_USB: usize = 2004;
const ID_BTN_ENABLE_USB: usize = 2005;
const ID_LBL_WIFI: usize = 2006;
const ID_BTN_COPY_IP: usize = 2007;
const ID_LBL_VFR: usize = 2008;
const ID_BTN_FPS30: usize = 2009;
const ID_BTN_FPS45: usize = 2010;
const ID_BTN_FPS60: usize = 2011;
const ID_CHK_AUTOSTART: usize = 2012;
const ID_BTN_TOGGLE_LOGS: usize = 2013;
const ID_BTN_CLEAR: usize = 2014;
const ID_EDIT_LOGS: usize = 2015;

const BS_OWNERDRAW_STYLE: u32 = 0x000B;
const ES_MULTILINE_STYLE: u32 = 0x0004;
const ES_AUTOVSCROLL_STYLE: u32 = 0x0040;
const ES_READONLY_STYLE: u32 = 0x0800;
const EM_SETSEL_MSG: u32 = 0x00B1;
const EM_SCROLLCARET_MSG: u32 = 0x00B7;

const WIN_WIDTH: i32 = 540;
const WIN_HEIGHT_COLLAPSED: i32 = 286;
const WIN_HEIGHT_EXPANDED: i32 = 468;

// Monochrome Liquid Glass warm-stone palette (COLORREF = 0x00BBGGRR — zero neon color)
const COL_CANVAS: u32 = 0x0016_1C19; // #191C16 deep smoked stone glass
const COL_GLASS_SURFACE: u32 = 0x0026_2E2A; // #2A2E26 translucent frosted glass pill
const COL_GLASS_PRESSED: u32 = 0x0034_3E38; // #383E34 pressed frosted state
const COL_GLASS_BORDER: u32 = 0x004E_5952; // #52594E delicate crystal hairline rim
const COL_ACTIVE_PILL: u32 = 0x00EE_F4F4; // #F4F4EE crisp alabaster active pill
const COL_ACTIVE_RIM: u32 = 0x00FA_FFFF; // #FFFFFA specular white rim
const COL_SWITCH_ON: u32 = 0x00AC_B8B4; // #B4B8AC frosted monochrome active track
const COL_SWITCH_OFF: u32 = 0x002E_3632; // #32362E muted stone off track
const COL_EDIT_BG: u32 = 0x001B_211E; // #1E211B smoked glass log well

const TXT_PRIMARY: COLORREF = COLORREF(0x00F0_F5F5); // #F5F5F0 crisp alabaster white
const TXT_MUTED: COLORREF = COLORREF(0x009E_AAA6); // #A6AA9E warm stone secondary label
const TXT_ON_LIGHT: COLORREF = COLORREF(0x0013_1917); // #171913 deep ink on active alabaster pill
const TXT_LOG: COLORREF = COLORREF(0x00DC_E3DF); // #DFE3DC clean monochrome log text

struct SharedUiState {
    usb_text: String,
    wifi_text: String,
    wifi_ip_only: String,
    logs: VecDeque<String>,
    logs_dirty: bool,
    network_dirty: bool,
    fps_dirty: bool,
    autostart_checked: bool,
    logs_expanded: bool,
    target_fps: Arc<AtomicU8>,
    on_adb_click: Option<Box<dyn Fn() + Send + Sync>>,
}

static UI_STATE: OnceLock<Mutex<SharedUiState>> = OnceLock::new();

fn ui_state() -> &'static Mutex<SharedUiState> {
    UI_STATE.get_or_init(|| {
        Mutex::new(SharedUiState {
            usb_text: "USB (ADB)  ·  127.0.0.1:29500".to_string(),
            wifi_text: "Wi-Fi LAN  ·  detecting...".to_string(),
            wifi_ip_only: "127.0.0.1:29500".to_string(),
            logs: VecDeque::with_capacity(220),
            logs_dirty: true,
            network_dirty: true,
            fps_dirty: true,
            autostart_checked: is_autostart_enabled(),
            logs_expanded: false,
            target_fps: Arc::new(AtomicU8::new(60)),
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

pub fn set_network_info(info: &str) {
    if let Ok(mut st) = ui_state().lock() {
        if let Some(pos) = info.find("Wi-Fi:") {
            let part = info[pos + 6..].trim();
            st.wifi_text = format!("Wi-Fi LAN  ·  {}", part);
            st.wifi_ip_only = part.to_string();
        } else {
            st.wifi_text = format!("Wi-Fi LAN  ·  {}", info);
            st.wifi_ip_only = info.to_string();
        }
        st.network_dirty = true;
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
    glass_brush: HBRUSH,
    pressed_brush: HBRUSH,
    accent_brush: HBRUSH,
    switch_on_brush: HBRUSH,
    switch_off_brush: HBRUSH,
    knob_brush: HBRUSH,
    glass_pen: HPEN,
    accent_pen: HPEN,
    knob_pen: HPEN,
    font_title: HFONT,
    font_ui: HFONT,
    font_bold: HFONT,
    font_mono: HFONT,
    app_icon: HICON,
    hwnd_usb: HWND,
    hwnd_wifi: HWND,
    hwnd_autostart: HWND,
    hwnd_btn_30: HWND,
    hwnd_btn_45: HWND,
    hwnd_btn_60: HWND,
    hwnd_btn_toggle_logs: HWND,
    hwnd_btn_clear: HWND,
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

        let sx = GetSystemMetrics(SM_CXSCREEN);
        let sy = GetSystemMetrics(SM_CYSCREEN);
        let pos_x = ((sx - WIN_WIDTH) / 2).max(40);
        let pos_y = ((sy - WIN_HEIGHT_COLLAPSED) / 2).max(40);

        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class_name,
            w!("KokoDisplay Host"),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
            pos_x,
            pos_y,
            WIN_WIDTH,
            WIN_HEIGHT_COLLAPSED,
            None,
            None,
            hinst,
            None,
        )?;

        SendMessageW(hwnd, WM_SETICON, WPARAM(0), LPARAM(app_icon.0 as isize));
        SendMessageW(hwnd, WM_SETICON, WPARAM(1), LPARAM(app_icon.0 as isize));

        // Dark mode + Windows 11 rounded corners + Acrylic Crystal Glass backdrop
        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const i32 as *const _,
            4,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &DWMWCP_ROUND as *const i32 as *const _,
            4,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &DWMSBT_TRANSIENTWINDOW as *const i32 as *const _,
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
    let tip = to_wide("KokoDisplay Host");
    let len = tip.len().min(nid.szTip.len());
    nid.szTip[..len].copy_from_slice(&tip[..len]);
    let _ = Shell_NotifyIconW(NIM_ADD, &nid);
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

unsafe fn apply_logs_visibility(hwnd: HWND, expanded: bool) {
    GDI.with(|cell| {
        if let Some(ref g) = *cell.borrow() {
            let cmd = if expanded { SW_SHOW } else { SW_HIDE };
            let _ = ShowWindow(g.hwnd_edit_logs, cmd);
            let _ = ShowWindow(g.hwnd_btn_clear, cmd);
            let _ = InvalidateRect(g.hwnd_btn_toggle_logs, None, true);
        }
    });

    let mut rc = RECT::default();
    if GetWindowRect(hwnd, &mut rc).is_ok() {
        let target_h = if expanded {
            WIN_HEIGHT_EXPANDED
        } else {
            WIN_HEIGHT_COLLAPSED
        };
        let _ = SetWindowPos(
            hwnd,
            None,
            rc.left,
            rc.top,
            WIN_WIDTH,
            target_h,
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CREATE => {
            let font_title = make_font("Segoe UI Variable Display", -20, 700);
            let font_ui = make_font("Segoe UI Variable Text", -13, 400);
            let font_bold = make_font("Segoe UI Variable Text", -13, 600);
            let font_mono = make_font("Cascadia Mono", -12, 400);

            // 1. Clean Header (X closes directly to hidden tray icons; no Tray button or standby status row)
            let _lbl_title = create_child(
                hwnd,
                w!("STATIC"),
                "KokoDisplay Host",
                WS_CHILD | WS_VISIBLE,
                22,
                16,
                280,
                30,
                ID_LBL_TITLE,
                font_title,
            );

            // 2. USB & Wi-Fi Crystal Glass iOS controls
            let hwnd_usb = create_child(
                hwnd,
                w!("STATIC"),
                "USB (ADB)  ·  127.0.0.1:29500",
                WS_CHILD | WS_VISIBLE,
                22,
                56,
                235,
                20,
                ID_LBL_USB,
                font_ui,
            );
            let _btn_enable_usb = create_child(
                hwnd,
                w!("BUTTON"),
                "Enable USB",
                WINDOW_STYLE((WS_CHILD | WS_VISIBLE).0 | BS_OWNERDRAW_STYLE),
                22,
                82,
                122,
                34,
                ID_BTN_ENABLE_USB,
                font_bold,
            );

            let hwnd_wifi = create_child(
                hwnd,
                w!("STATIC"),
                "Wi-Fi LAN  ·  detecting...",
                WS_CHILD | WS_VISIBLE,
                268,
                56,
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
                268,
                82,
                112,
                34,
                ID_BTN_COPY_IP,
                font_bold,
            );

            // 3. VFR Limit (60 FPS default) — iOS Crystal Glass segmented pills
            let _lbl_vfr = create_child(
                hwnd,
                w!("STATIC"),
                "VFR Limit",
                WS_CHILD | WS_VISIBLE,
                22,
                138,
                110,
                24,
                ID_LBL_VFR,
                font_ui,
            );
            let hwnd_btn_30 = create_child(
                hwnd,
                w!("BUTTON"),
                "30 FPS",
                WINDOW_STYLE((WS_CHILD | WS_VISIBLE).0 | BS_OWNERDRAW_STYLE),
                268,
                132,
                74,
                34,
                ID_BTN_FPS30,
                font_bold,
            );
            let hwnd_btn_45 = create_child(
                hwnd,
                w!("BUTTON"),
                "45 FPS",
                WINDOW_STYLE((WS_CHILD | WS_VISIBLE).0 | BS_OWNERDRAW_STYLE),
                350,
                132,
                74,
                34,
                ID_BTN_FPS45,
                font_bold,
            );
            let hwnd_btn_60 = create_child(
                hwnd,
                w!("BUTTON"),
                "60 FPS",
                WINDOW_STYLE((WS_CHILD | WS_VISIBLE).0 | BS_OWNERDRAW_STYLE),
                432,
                132,
                74,
                34,
                ID_BTN_FPS60,
                font_bold,
            );

            // 4. Launch with Windows — authentic iOS Crystal Glass toggle switch
            let hwnd_autostart = create_child(
                hwnd,
                w!("BUTTON"),
                "Launch with Windows (start minimized in tray)",
                WINDOW_STYLE((WS_CHILD | WS_VISIBLE).0 | BS_OWNERDRAW_STYLE),
                22,
                180,
                484,
                30,
                ID_CHK_AUTOSTART,
                font_ui,
            );

            // 5. Collapsible Recent activity disclosure header (collapsed by default)
            let hwnd_btn_toggle_logs = create_child(
                hwnd,
                w!("BUTTON"),
                "Recent activity",
                WINDOW_STYLE((WS_CHILD | WS_VISIBLE).0 | BS_OWNERDRAW_STYLE),
                22,
                218,
                176,
                28,
                ID_BTN_TOGGLE_LOGS,
                font_bold,
            );
            let hwnd_btn_clear = create_child(
                hwnd,
                w!("BUTTON"),
                "Clear",
                WINDOW_STYLE(WS_CHILD.0 | BS_OWNERDRAW_STYLE),
                434,
                218,
                72,
                28,
                ID_BTN_CLEAR,
                font_ui,
            );

            // 6. Log viewer (hidden while collapsed)
            let hwnd_edit_logs = create_child(
                hwnd,
                w!("EDIT"),
                "",
                WINDOW_STYLE(
                    WS_CHILD.0
                        | ES_MULTILINE_STYLE
                        | ES_READONLY_STYLE
                        | ES_AUTOVSCROLL_STYLE
                        | WS_VSCROLL.0,
                ),
                22,
                254,
                484,
                166,
                ID_EDIT_LOGS,
                font_mono,
            );

            let bg_brush = CreateSolidBrush(COLORREF(COL_CANVAS));
            let edit_brush = CreateSolidBrush(COLORREF(COL_EDIT_BG));
            let glass_brush = CreateSolidBrush(COLORREF(COL_GLASS_SURFACE));
            let pressed_brush = CreateSolidBrush(COLORREF(COL_GLASS_PRESSED));
            let accent_brush = CreateSolidBrush(COLORREF(COL_ACTIVE_PILL));
            let switch_on_brush = CreateSolidBrush(COLORREF(COL_SWITCH_ON));
            let switch_off_brush = CreateSolidBrush(COLORREF(COL_SWITCH_OFF));
            let knob_brush = CreateSolidBrush(TXT_PRIMARY);
            let glass_pen = CreatePen(PS_SOLID, 1, COLORREF(COL_GLASS_BORDER));
            let accent_pen = CreatePen(PS_SOLID, 1, COLORREF(COL_ACTIVE_RIM));
            let knob_pen = CreatePen(PS_SOLID, 1, COLORREF(COL_GLASS_BORDER));

            GDI.with(|cell| {
                *cell.borrow_mut() = Some(GdiHandles {
                    bg_brush,
                    edit_brush,
                    glass_brush,
                    pressed_brush,
                    accent_brush,
                    switch_on_brush,
                    switch_off_brush,
                    knob_brush,
                    glass_pen,
                    accent_pen,
                    knob_pen,
                    font_title,
                    font_ui,
                    font_bold,
                    font_mono,
                    app_icon: HICON::default(),
                    hwnd_usb,
                    hwnd_wifi,
                    hwnd_autostart,
                    hwnd_btn_30,
                    hwnd_btn_45,
                    hwnd_btn_60,
                    hwnd_btn_toggle_logs,
                    hwnd_btn_clear,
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
            // El visor de log es un EDIT de solo lectura: Windows lo pinta con WM_CTLCOLORSTATIC.
            // Con fondo TRANSPARENT el texto nuevo se dibujaba encima del anterior (texto encimado).
            let log_brush = GDI.with(|cell| {
                cell.borrow().as_ref().and_then(|g| {
                    if ctl_hwnd == g.hwnd_edit_logs {
                        Some(g.edit_brush.0 as isize)
                    } else {
                        None
                    }
                })
            });
            if let Some(b) = log_brush {
                SetTextColor(hdc, TXT_LOG);
                SetBkMode(hdc, OPAQUE);
                SetBkColor(hdc, COLORREF(COL_EDIT_BG));
                return LRESULT(b);
            }
            GDI.with(|cell| {
                if let Some(ref g) = *cell.borrow() {
                    let is_net = ctl_hwnd == g.hwnd_usb || ctl_hwnd == g.hwnd_wifi;
                    SetTextColor(hdc, if is_net { TXT_MUTED } else { TXT_PRIMARY });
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
            SetTextColor(hdc, TXT_LOG);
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
                    // iOS Sliding Toggle Switch for Launch with Windows
                    if dis.CtlID == ID_CHK_AUTOSTART as u32 {
                        FillRect(dis.hDC, &dis.rcItem, g.bg_brush);
                        let checked = ui_state()
                            .lock()
                            .map(|s| s.autostart_checked)
                            .unwrap_or(false);

                        let track_w = 42;
                        let track_h = 24;
                        let track_top = dis.rcItem.top + ((dis.rcItem.bottom - dis.rcItem.top) - track_h) / 2;
                        let track_left = dis.rcItem.left;

                        let old_brush = SelectObject(
                            dis.hDC,
                            HGDIOBJ(if checked { g.switch_on_brush.0 } else { g.switch_off_brush.0 }),
                        );
                        let old_pen = SelectObject(dis.hDC, HGDIOBJ(g.glass_pen.0));
                        let _ = RoundRect(
                            dis.hDC,
                            track_left,
                            track_top,
                            track_left + track_w,
                            track_top + track_h,
                            track_h,
                            track_h,
                        );

                        let knob_d = 18;
                        let knob_y = track_top + 3;
                        let knob_x = if checked {
                            track_left + track_w - knob_d - 3
                        } else {
                            track_left + 3
                        };
                        SelectObject(dis.hDC, HGDIOBJ(g.knob_brush.0));
                        SelectObject(dis.hDC, HGDIOBJ(g.knob_pen.0));
                        let _ = Ellipse(dis.hDC, knob_x, knob_y, knob_x + knob_d, knob_y + knob_d);
                        SelectObject(dis.hDC, old_brush);
                        SelectObject(dis.hDC, old_pen);

                        let mut buf = [0u16; 128];
                        let len = GetWindowTextW(dis.hwndItem, &mut buf).max(0) as usize;
                        let mut label_rc = dis.rcItem;
                        label_rc.left = track_left + track_w + 12;
                        SetBkMode(dis.hDC, TRANSPARENT);
                        SetTextColor(dis.hDC, TXT_PRIMARY);
                        DrawTextW(
                            dis.hDC,
                            &mut buf[..len],
                            &mut label_rc,
                            DT_VCENTER | DT_SINGLELINE,
                        );
                        return;
                    }

                    // Collapsible Recent Activity Disclosure Button
                    if dis.CtlID == ID_BTN_TOGGLE_LOGS as u32 {
                        FillRect(dis.hDC, &dis.rcItem, g.bg_brush);
                        let expanded = ui_state()
                            .lock()
                            .map(|s| s.logs_expanded)
                            .unwrap_or(false);
                        let label = if expanded {
                            "⌄  Recent activity"
                        } else {
                            "›  Recent activity"
                        };
                        let mut wide = to_wide(label);
                        let text_len = wide.len().saturating_sub(1);
                        let mut rc = dis.rcItem;
                        SetBkMode(dis.hDC, TRANSPARENT);
                        SetTextColor(dis.hDC, TXT_MUTED);
                        DrawTextW(
                            dis.hDC,
                            &mut wide[..text_len],
                            &mut rc,
                            DT_VCENTER | DT_SINGLELINE,
                        );
                        return;
                    }

                    // iOS Crystal Glass Pill / Squircle Button
                    FillRect(dis.hDC, &dis.rcItem, g.bg_brush);
                    let pressed = (dis.itemState.0 & 0x0001) != 0;
                    let cur_fps = ui_state()
                        .lock()
                        .map(|s| s.target_fps.load(Ordering::Relaxed))
                        .unwrap_or(60);
                    let is_active_fps = (dis.CtlID == ID_BTN_FPS30 as u32 && cur_fps == 30)
                        || (dis.CtlID == ID_BTN_FPS45 as u32 && cur_fps == 45)
                        || (dis.CtlID == ID_BTN_FPS60 as u32 && cur_fps == 60);

                    let fill = if is_active_fps {
                        g.accent_brush
                    } else if pressed {
                        g.pressed_brush
                    } else {
                        g.glass_brush
                    };
                    let pen = if is_active_fps {
                        g.accent_pen
                    } else {
                        g.glass_pen
                    };

                    let radius = 16;
                    let old_brush = SelectObject(dis.hDC, HGDIOBJ(fill.0));
                    let old_pen = SelectObject(dis.hDC, HGDIOBJ(pen.0));
                    let _ = RoundRect(
                        dis.hDC,
                        dis.rcItem.left,
                        dis.rcItem.top,
                        dis.rcItem.right,
                        dis.rcItem.bottom,
                        radius,
                        radius,
                    );
                    SelectObject(dis.hDC, old_brush);
                    SelectObject(dis.hDC, old_pen);

                    let mut buf = [0u16; 64];
                    let len = GetWindowTextW(dis.hwndItem, &mut buf).max(0) as usize;
                    let mut rc = dis.rcItem;
                    SetBkMode(dis.hDC, TRANSPARENT);
                    SetTextColor(dis.hDC, if is_active_fps { TXT_ON_LIGHT } else { TXT_PRIMARY });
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
            let id = (wparam.0 & 0xFFFF) as usize;
            match id {
                ID_BTN_ENABLE_USB => {
                    let cb = ui_state().lock().ok().and_then(|st| {
                        st.on_adb_click.as_ref().map(|f| f as *const (dyn Fn() + Send + Sync))
                    });
                    if let Some(ptr) = cb {
                        (*ptr)();
                    }
                }
                ID_BTN_COPY_IP => {
                    let ip = ui_state()
                        .lock()
                        .map(|s| s.wifi_ip_only.clone())
                        .unwrap_or_default();
                    copy_to_clipboard(&ip);
                    push_log(&format!("Copied Wi-Fi address to clipboard: {}", ip));
                }
                ID_BTN_FPS30 => set_fps(30),
                ID_BTN_FPS45 => set_fps(45),
                ID_BTN_FPS60 => set_fps(60),
                ID_CHK_AUTOSTART | ID_TRAY_AUTOSTART => {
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
                            "Launch with Windows enabled (starts minimized in tray)."
                        } else {
                            "Launch with Windows disabled."
                        });
                    }
                }
                ID_BTN_TOGGLE_LOGS => {
                    let next = {
                        let Ok(mut st) = ui_state().lock() else {
                            return LRESULT(0);
                        };
                        st.logs_expanded = !st.logs_expanded;
                        st.logs_expanded
                    };
                    apply_logs_visibility(hwnd, next);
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
        // Closing with X sends the host window directly to hidden system tray icons
        WM_CLOSE => {
            let _ = ShowWindow(hwnd, SW_HIDE);
            LRESULT(0)
        }
        WM_DESTROY => {
            remove_tray_icon(hwnd);
            GDI.with(|cell| {
                if let Some(g) = cell.borrow_mut().take() {
                    let _ = DeleteObject(HGDIOBJ(g.bg_brush.0));
                    let _ = DeleteObject(HGDIOBJ(g.edit_brush.0));
                    let _ = DeleteObject(HGDIOBJ(g.glass_brush.0));
                    let _ = DeleteObject(HGDIOBJ(g.pressed_brush.0));
                    let _ = DeleteObject(HGDIOBJ(g.accent_brush.0));
                    let _ = DeleteObject(HGDIOBJ(g.switch_on_brush.0));
                    let _ = DeleteObject(HGDIOBJ(g.switch_off_brush.0));
                    let _ = DeleteObject(HGDIOBJ(g.knob_brush.0));
                    let _ = DeleteObject(HGDIOBJ(g.glass_pen.0));
                    let _ = DeleteObject(HGDIOBJ(g.accent_pen.0));
                    let _ = DeleteObject(HGDIOBJ(g.knob_pen.0));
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
        let network = if st.network_dirty {
            st.network_dirty = false;
            Some((st.usb_text.clone(), st.wifi_text.clone()))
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
        (network, fps_changed, logs)
    };

    let (network_opt, fps_changed, logs_opt) = snapshot;
    GDI.with(|cell| {
        let borrow = cell.borrow();
        let Some(ref g) = *borrow else {
            return;
        };
        unsafe {
            if let Some((usb, wifi)) = network_opt {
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
