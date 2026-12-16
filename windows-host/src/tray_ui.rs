use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Gdi::{
    CreateFontIndirectW, CreateSolidBrush, DeleteObject, DrawTextW, FillRect, FrameRect, SetBkColor,
    SetBkMode, SetTextColor, DT_CENTER, DT_SINGLELINE, DT_VCENTER, HBRUSH, HDC, HFONT, HGDIOBJ,
    LOGFONTW, OPAQUE, TRANSPARENT,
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
    AppendMenuW, CheckMenuItem, CreateIcon, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
    DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW,
    GetSystemMetrics, GetWindowTextW, LoadCursorW, LoadIconW, PostQuitMessage, RegisterClassW,
    SendMessageW, SetForegroundWindow, SetTimer, SetWindowTextW, ShowWindow, TrackPopupMenu,
    TranslateMessage, CS_HREDRAW, CS_VREDRAW, HICON, HMENU, IDC_ARROW, IDI_APPLICATION,
    MF_BYCOMMAND, MF_CHECKED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSG, SM_CXSCREEN, SM_CYSCREEN,
    SW_HIDE, SW_RESTORE, SW_SHOW, TPM_BOTTOMALIGN, TPM_LEFTALIGN, WINDOW_EX_STYLE, WINDOW_STYLE,
    WM_APP, WM_CLOSE, WM_COMMAND, WM_CREATE, WM_CTLCOLORBTN, WM_CTLCOLOREDIT, WM_CTLCOLORSTATIC,
    WM_DESTROY, WM_DRAWITEM, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_RBUTTONUP, WM_SETFONT, WM_SETICON,
    WM_TIMER, WNDCLASSW, WS_BORDER, WS_CAPTION, WS_CHILD, WS_MINIMIZEBOX, WS_OVERLAPPED,
    WS_SYSMENU, WS_VISIBLE, WS_VSCROLL,
};

const WM_TRAYICON: u32 = WM_APP + 1;
const ID_TRAY_OPEN: usize = 1001;
const ID_TRAY_AUTOSTART: usize = 1002;
const ID_TRAY_EXIT: usize = 1003;

const ID_LBL_TITLE: usize = 2001;
const ID_LBL_SUBTITLE: usize = 2002;
const ID_LBL_STATUS: usize = 2003;
const ID_LBL_NETWORK: usize = 2004;
const ID_CHK_AUTOSTART: usize = 2005;
const ID_BTN_FPS: usize = 2006;
const ID_BTN_ADB: usize = 2007;
const ID_BTN_HIDE: usize = 2008;
const ID_BTN_CLEAR: usize = 2009;
const ID_LBL_LOGS: usize = 2010;
const ID_EDIT_LOGS: usize = 2011;

const BS_AUTOCHECKBOX_STYLE: u32 = 0x0003;
const BS_OWNERDRAW_STYLE: u32 = 0x000B;
const ES_MULTILINE_STYLE: u32 = 0x0004;
const ES_AUTOVSCROLL_STYLE: u32 = 0x0040;
const ES_READONLY_STYLE: u32 = 0x0800;
const BM_GETCHECK_MSG: u32 = 0x00F0;
const BM_SETCHECK_MSG: u32 = 0x00F1;
const EM_SETSEL_MSG: u32 = 0x00B1;
const EM_SCROLLCARET_MSG: u32 = 0x00B7;

struct SharedUiState {
    status_text: String,
    network_text: String,
    logs: VecDeque<String>,
    logs_dirty: bool,
    status_dirty: bool,
    fps_dirty: bool,
    tray_tip_shown: bool,
    target_fps: Arc<AtomicU8>,
    on_adb_click: Option<Box<dyn Fn() + Send + Sync>>,
}

static UI_STATE: OnceLock<Mutex<SharedUiState>> = OnceLock::new();

fn ui_state() -> &'static Mutex<SharedUiState> {
    UI_STATE.get_or_init(|| {
        Mutex::new(SharedUiState {
            status_text: "En espera — Monitor virtual apagado (0 MB VRAM)".to_string(),
            network_text: "USB: 127.0.0.1:29500  |  Wi-Fi: detectando IP...".to_string(),
            logs: VecDeque::with_capacity(220),
            logs_dirty: true,
            status_dirty: true,
            fps_dirty: true,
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
        st.network_text = info.to_string();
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
    log_brush: HBRUSH,
    btn_brush: HBRUSH,
    btn_pressed_brush: HBRUSH,
    border_brush: HBRUSH,
    accent_border_brush: HBRUSH,
    font_title: HFONT,
    font_ui: HFONT,
    font_mono: HFONT,
    app_icon: HICON,
    hwnd_status: HWND,
    hwnd_network: HWND,
    hwnd_autostart: HWND,
    hwnd_btn_fps: HWND,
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

fn create_kokodisplay_icon(hinst: HINSTANCE) -> HICON {
    // Ícono 32x32 BGRA nítido: letras "KD" sobre fondo verde musgo (#3F5E3D)
    let mut xor = [0u8; 32 * 32 * 4];
    let and_mask = [0u8; 32 * 4];
    for y in 0..32usize {
        for x in 0..32usize {
            let idx = (y * 32 + x) * 4;
            let in_bounds = (1..=30).contains(&x) && (1..=30).contains(&y);
            let corner_cut = ((x == 1 || x == 30) && (y <= 2 || y >= 29))
                || ((y == 1 || y == 30) && (x <= 2 || x >= 29));
            let px = if !in_bounds || corner_cut {
                [0, 0, 0, 0]
            } else {
                let on_border = x == 1 || x == 30 || y == 1 || y == 30
                    || ((x == 2 || x == 29) && (y == 2 || y == 29));
                let k_stem = (5..=7).contains(&x) && (8..=23).contains(&y);
                let k_up = (8..=15).contains(&y) && {
                    let cx = 8 + ((15 - y) * 5) / 7;
                    (cx..=(cx + 2).min(14)).contains(&x)
                };
                let k_dn = (16..=23).contains(&y) && {
                    let cx = 8 + ((y - 16) * 5) / 7;
                    (cx..=(cx + 2).min(14)).contains(&x)
                };
                let d_stem = (17..=19).contains(&x) && (8..=23).contains(&y);
                let d_top = (8..=10).contains(&y)
                    && (19..=(if y == 8 { 23 } else { 24 })).contains(&x);
                let d_bot = (21..=23).contains(&y)
                    && (19..=(if y == 23 { 23 } else { 24 })).contains(&x);
                let d_curve = ((y == 10 || y == 21) && (22..=25).contains(&x))
                    || ((y == 11 || y == 20) && (23..=26).contains(&x))
                    || ((12..=19).contains(&y) && (24..=26).contains(&x));

                if k_stem || k_up || k_dn || d_stem || d_top || d_bot || d_curve {
                    [231, 254, 247, 255]
                } else if on_border {
                    [96, 140, 101, 255]
                } else {
                    let r = (75 - (y * 22) / 31) as u8;
                    let g = (111 - (y * 31) / 31) as u8;
                    let b = (72 - (y * 20) / 31) as u8;
                    [b, g, r, 255]
                }
            };
            xor[idx] = px[0];
            xor[idx + 1] = px[1];
            xor[idx + 2] = px[2];
            xor[idx + 3] = px[3];
        }
    }
    unsafe {
        CreateIcon(hinst, 32, 32, 1, 32, and_mask.as_ptr(), xor.as_ptr())
            .ok()
            .or_else(|| LoadIconW(None, IDI_APPLICATION).ok())
            .unwrap_or_default()
    }
}

pub fn run_window_and_tray(start_hidden: bool) -> anyhow::Result<()> {
    unsafe {
        let hmod = GetModuleHandleW(None)?;
        let hinst = HINSTANCE(hmod.0);
        let app_icon = create_kokodisplay_icon(hinst);
        let bg_brush = CreateSolidBrush(COLORREF(0x002A_170F)); // #0F172A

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

        let win_w = 570;
        let win_h = 500;
        let sx = GetSystemMetrics(SM_CXSCREEN);
        let sy = GetSystemMetrics(SM_CYSCREEN);
        let pos_x = ((sx - win_w) / 2).max(40);
        let pos_y = ((sy - win_h) / 2).max(40);

        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class_name,
            w!("KokoDisplay Host — Monitor Virtual"),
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
    let tip = to_wide("KokoDisplay Host — Esperando Samsung Tab A9");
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
    let title = to_wide("KokoDisplay sigue activo");
    let body = to_wide("Minimizado en iconos ocultos. La pantalla virtual se encenderá al abrir la app en tu Tab A9.");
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
            let font_title = make_font("Segoe UI", -21, 700);
            let font_ui = make_font("Segoe UI", -14, 400);
            let font_mono = make_font("Consolas", -13, 400);

            let _lbl_title = create_child(
                hwnd,
                w!("STATIC"),
                "KokoDisplay Host",
                WS_CHILD | WS_VISIBLE,
                20,
                16,
                280,
                28,
                ID_LBL_TITLE,
                font_title,
            );
            let _lbl_sub = create_child(
                hwnd,
                w!("STATIC"),
                "Pantalla virtual bajo demanda · Samsung Tab A9",
                WS_CHILD | WS_VISIBLE,
                20,
                46,
                420,
                20,
                ID_LBL_SUBTITLE,
                font_ui,
            );
            let hwnd_status = create_child(
                hwnd,
                w!("STATIC"),
                "En espera — Monitor virtual apagado (0 MB VRAM)",
                WS_CHILD | WS_VISIBLE,
                20,
                78,
                512,
                24,
                ID_LBL_STATUS,
                font_ui,
            );
            let hwnd_network = create_child(
                hwnd,
                w!("STATIC"),
                "USB: 127.0.0.1:29500  |  Wi-Fi: detectando...",
                WS_CHILD | WS_VISIBLE,
                20,
                104,
                512,
                20,
                ID_LBL_NETWORK,
                font_ui,
            );

            let hwnd_autostart = create_child(
                hwnd,
                w!("BUTTON"),
                "Iniciar automáticamente con Windows (minimizado)",
                WINDOW_STYLE((WS_CHILD | WS_VISIBLE).0 | BS_AUTOCHECKBOX_STYLE),
                20,
                138,
                360,
                24,
                ID_CHK_AUTOSTART,
                font_ui,
            );
            let auto_on = is_autostart_enabled();
            SendMessageW(
                hwnd_autostart,
                BM_SETCHECK_MSG,
                WPARAM(usize::from(auto_on)),
                LPARAM(0),
            );

            let hwnd_btn_fps = create_child(
                hwnd,
                w!("BUTTON"),
                "FPS: 45",
                WINDOW_STYLE((WS_CHILD | WS_VISIBLE).0 | BS_OWNERDRAW_STYLE),
                20,
                172,
                115,
                32,
                ID_BTN_FPS,
                font_ui,
            );
            let _btn_adb = create_child(
                hwnd,
                w!("BUTTON"),
                "Activar USB",
                WINDOW_STYLE((WS_CHILD | WS_VISIBLE).0 | BS_OWNERDRAW_STYLE),
                145,
                172,
                120,
                32,
                ID_BTN_ADB,
                font_ui,
            );
            let _btn_hide = create_child(
                hwnd,
                w!("BUTTON"),
                "Ocultar en bandeja",
                WINDOW_STYLE((WS_CHILD | WS_VISIBLE).0 | BS_OWNERDRAW_STYLE),
                275,
                172,
                150,
                32,
                ID_BTN_HIDE,
                font_ui,
            );
            let _btn_clear = create_child(
                hwnd,
                w!("BUTTON"),
                "Limpiar",
                WINDOW_STYLE((WS_CHILD | WS_VISIBLE).0 | BS_OWNERDRAW_STYLE),
                435,
                172,
                97,
                32,
                ID_BTN_CLEAR,
                font_ui,
            );

            let _lbl_logs = create_child(
                hwnd,
                w!("STATIC"),
                "Actividad y logs en vivo:",
                WS_CHILD | WS_VISIBLE,
                20,
                216,
                240,
                20,
                ID_LBL_LOGS,
                font_ui,
            );

            let hwnd_edit_logs = create_child(
                hwnd,
                w!("EDIT"),
                "",
                WINDOW_STYLE(
                    (WS_CHILD | WS_VISIBLE | WS_VSCROLL | WS_BORDER).0
                        | ES_MULTILINE_STYLE
                        | ES_AUTOVSCROLL_STYLE
                        | ES_READONLY_STYLE,
                ),
                20,
                240,
                512,
                205,
                ID_EDIT_LOGS,
                font_mono,
            );

            let handles = GdiHandles {
                bg_brush: CreateSolidBrush(COLORREF(0x002A_170F)),           // #0F172A
                log_brush: CreateSolidBrush(COLORREF(0x001E_110A)),          // #0A111E
                btn_brush: CreateSolidBrush(COLORREF(0x003B_291E)),          // #1E293B
                btn_pressed_brush: CreateSolidBrush(COLORREF(0x0055_4133)),  // #334155
                border_brush: CreateSolidBrush(COLORREF(0x0069_5547)),       // #475569
                accent_border_brush: CreateSolidBrush(COLORREF(0x00EE_D322)),// #22D3EE
                font_title,
                font_ui,
                font_mono,
                app_icon: HICON::default(),
                hwnd_status,
                hwnd_network,
                hwnd_autostart,
                hwnd_btn_fps,
                hwnd_edit_logs,
            };
            GDI.with(|cell| *cell.borrow_mut() = Some(handles));
            SetTimer(hwnd, 1, 150, None);
            LRESULT(0)
        }

        WM_TIMER => {
            sync_ui_from_shared();
            LRESULT(0)
        }

        WM_CTLCOLORSTATIC => {
            let hdc = HDC(wparam.0 as *mut core::ffi::c_void);
            let ctrl = HWND(lparam.0 as *mut core::ffi::c_void);
            let mut is_status = false;
            let mut is_sub = false;
            let mut is_readonly_edit = false;
            GDI.with(|cell| {
                if let Some(ref g) = *cell.borrow() {
                    is_status = ctrl == g.hwnd_status;
                    is_readonly_edit = ctrl == g.hwnd_edit_logs;
                    if is_readonly_edit {
                        SetTextColor(hdc, COLORREF(0x00E1_D5CB)); // #CBD5E1
                        SetBkColor(hdc, COLORREF(0x001E_110A));
                        return;
                    }
                    is_sub = !is_status && ctrl != g.hwnd_autostart;
                    let text_col = if is_status {
                        COLORREF(0x00EE_D322) // #22D3EE cian
                    } else if is_sub {
                        COLORREF(0x00F8_FAFC)
                    } else {
                        COLORREF(0x00E8_DFD4)
                    };
                    SetTextColor(hdc, text_col);
                    SetBkMode(hdc, TRANSPARENT);
                }
            });
            let brush_ptr = GDI.with(|cell| {
                cell.borrow()
                    .as_ref()
                    .map(|g| {
                        if is_readonly_edit {
                            g.log_brush.0 as isize
                        } else {
                            g.bg_brush.0 as isize
                        }
                    })
                    .unwrap_or(0)
            });
            LRESULT(brush_ptr)
        }

        WM_CTLCOLOREDIT => {
            let hdc = HDC(wparam.0 as *mut core::ffi::c_void);
            SetTextColor(hdc, COLORREF(0x00E1_D5CB));
            SetBkColor(hdc, COLORREF(0x001E_110A));
            let brush_ptr = GDI.with(|cell| {
                cell.borrow().as_ref().map(|g| g.log_brush.0 as isize).unwrap_or(0)
            });
            LRESULT(brush_ptr)
        }

        WM_CTLCOLORBTN => {
            let brush_ptr = GDI.with(|cell| {
                cell.borrow().as_ref().map(|g| g.bg_brush.0 as isize).unwrap_or(0)
            });
            LRESULT(brush_ptr)
        }

        WM_DRAWITEM => {
            let dis = &*(lparam.0 as *const DRAWITEMSTRUCT);
            GDI.with(|cell| {
                if let Some(ref g) = *cell.borrow() {
                    let pressed = (dis.itemState.0 & 0x0001) != 0;
                    let fill = if pressed { g.btn_pressed_brush } else { g.btn_brush };
                    let border = if dis.CtlID == ID_BTN_FPS as u32 {
                        g.accent_border_brush
                    } else {
                        g.border_brush
                    };
                    FillRect(dis.hDC, &dis.rcItem, fill);
                    FrameRect(dis.hDC, &dis.rcItem, border);

                    let mut buf = [0u16; 64];
                    let len = GetWindowTextW(dis.hwndItem, &mut buf).max(0) as usize;
                    let mut rc = dis.rcItem;
                    SetBkMode(dis.hDC, OPAQUE);
                    SetBkColor(
                        dis.hDC,
                        if pressed {
                            COLORREF(0x0055_4133)
                        } else {
                            COLORREF(0x003B_291E)
                        },
                    );
                    SetTextColor(dis.hDC, COLORREF(0x00FA_F8F8));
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
                ID_CHK_AUTOSTART => {
                    GDI.with(|cell| {
                        if let Some(ref g) = *cell.borrow() {
                            let checked =
                                SendMessageW(g.hwnd_autostart, BM_GETCHECK_MSG, WPARAM(0), LPARAM(0)).0
                                    != 0;
                            if let Err(e) = set_autostart_enabled(checked) {
                                push_log(&format!("Error actualizando inicio con Windows: {:#}", e));
                            } else {
                                push_log(if checked {
                                    "Inicio automático con Windows activado."
                                } else {
                                    "Inicio automático con Windows desactivado."
                                });
                            }
                        }
                    });
                }
                ID_TRAY_AUTOSTART => {
                    let next = !is_autostart_enabled();
                    if set_autostart_enabled(next).is_ok() {
                        GDI.with(|cell| {
                            if let Some(ref g) = *cell.borrow() {
                                SendMessageW(
                                    g.hwnd_autostart,
                                    BM_SETCHECK_MSG,
                                    WPARAM(usize::from(next)),
                                    LPARAM(0),
                                );
                            }
                        });
                    }
                }
                ID_BTN_FPS => {
                    if let Ok(mut st) = ui_state().lock() {
                        let cur = st.target_fps.load(Ordering::Relaxed);
                        let next = match cur {
                            30 => 45,
                            45 => 60,
                            _ => 30,
                        };
                        st.target_fps.store(next, Ordering::Relaxed);
                        st.fps_dirty = true;
                        let msg = format!("Tope VFR cambiado a {} FPS desde PC.", next);
                        if st.logs.len() >= 180 {
                            st.logs.pop_front();
                        }
                        st.logs.push_back(msg);
                        st.logs_dirty = true;
                    }
                    sync_ui_from_shared();
                }
                ID_BTN_ADB => {
                    if let Ok(st) = ui_state().lock() {
                        if let Some(ref cb) = st.on_adb_click {
                            cb();
                        }
                    }
                }
                ID_BTN_HIDE => {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                    show_tray_balloon_once(hwnd);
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
            let ev = (lparam.0 as u32) & 0xFFFF;
            match ev {
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                    let _ = SetForegroundWindow(hwnd);
                }
                WM_RBUTTONUP => {
                    if let Ok(menu) = CreatePopupMenu() {
                        let _ = AppendMenuW(menu, MF_STRING, ID_TRAY_OPEN, w!("Abrir KokoDisplay"));
                        let _ = AppendMenuW(
                            menu,
                            MF_STRING,
                            ID_TRAY_AUTOSTART,
                            w!("Iniciar con Windows"),
                        );
                        let checked = if is_autostart_enabled() {
                            MF_CHECKED
                        } else {
                            MF_UNCHECKED
                        };
                        let _ = CheckMenuItem(
                            menu,
                            ID_TRAY_AUTOSTART as u32,
                            (MF_BYCOMMAND | checked).0,
                        );
                        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                        let _ = AppendMenuW(menu, MF_STRING, ID_TRAY_EXIT, w!("Salir"));

                        let mut pt = POINT::default();
                        let _ = GetCursorPos(&mut pt);
                        let _ = SetForegroundWindow(hwnd);
                        let _ = TrackPopupMenu(
                            menu,
                            TPM_LEFTALIGN | TPM_BOTTOMALIGN,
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
            // Al presionar "X" se oculta en iconos ocultos en lugar de cerrar el servidor
            let _ = ShowWindow(hwnd, SW_HIDE);
            show_tray_balloon_once(hwnd);
            LRESULT(0)
        }

        WM_DESTROY => {
            remove_tray_icon(hwnd);
            GDI.with(|cell| {
                if let Some(g) = cell.borrow_mut().take() {
                    let _ = DeleteObject(HGDIOBJ(g.bg_brush.0));
                    let _ = DeleteObject(HGDIOBJ(g.log_brush.0));
                    let _ = DeleteObject(HGDIOBJ(g.btn_brush.0));
                    let _ = DeleteObject(HGDIOBJ(g.btn_pressed_brush.0));
                    let _ = DeleteObject(HGDIOBJ(g.border_brush.0));
                    let _ = DeleteObject(HGDIOBJ(g.accent_border_brush.0));
                    let _ = DeleteObject(HGDIOBJ(g.font_title.0));
                    let _ = DeleteObject(HGDIOBJ(g.font_ui.0));
                    let _ = DeleteObject(HGDIOBJ(g.font_mono.0));
                    if !g.app_icon.is_invalid() {
                        let _ = DestroyIcon(g.app_icon);
                    }
                }
            });
            PostQuitMessage(0);
            LRESULT(0)
        }

        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn sync_ui_from_shared() {
    let snapshot = {
        let Ok(mut st) = ui_state().lock() else {
            return;
        };
        if !st.status_dirty && !st.logs_dirty && !st.fps_dirty {
            return;
        }
        let status = if st.status_dirty {
            st.status_dirty = false;
            Some((st.status_text.clone(), st.network_text.clone()))
        } else {
            None
        };
        let fps = if st.fps_dirty {
            st.fps_dirty = false;
            Some(st.target_fps.load(Ordering::Relaxed))
        } else {
            None
        };
        let logs = if st.logs_dirty {
            st.logs_dirty = false;
            Some(st.logs.iter().cloned().collect::<Vec<_>>().join("\r\n"))
        } else {
            None
        };
        (status, fps, logs)
    };

    GDI.with(|cell| {
        if let Some(ref g) = *cell.borrow() {
            if let Some((status_txt, net_txt)) = snapshot.0 {
                let sw = to_wide(&status_txt);
                let _ = SetWindowTextW(g.hwnd_status, PCWSTR(sw.as_ptr()));
                let nw = to_wide(&net_txt);
                let _ = SetWindowTextW(g.hwnd_network, PCWSTR(nw.as_ptr()));
            }
            if let Some(fps) = snapshot.1 {
                let fw = to_wide(&format!("FPS: {}", fps));
                let _ = SetWindowTextW(g.hwnd_btn_fps, PCWSTR(fw.as_ptr()));
            }
            if let Some(logs_txt) = snapshot.2 {
                let lw = to_wide(&logs_txt);
                let len = lw.len().saturating_sub(1);
                let _ = SetWindowTextW(g.hwnd_edit_logs, PCWSTR(lw.as_ptr()));
                SendMessageW(g.hwnd_edit_logs, EM_SETSEL_MSG, WPARAM(len), LPARAM(len as isize));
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
            return Err(anyhow::anyhow!("No se pudo abrir la clave Run del registro"));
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
            return Err(anyhow::anyhow!("No se pudo guardar la entrada de inicio"));
        }
        Ok(())
    }
}
