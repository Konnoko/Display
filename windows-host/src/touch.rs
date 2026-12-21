use anyhow::Result;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use kokodisplay_protocol::TouchAction;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplaySettingsW, DEVMODEW, ENUM_CURRENT_SETTINGS,
};
use windows::Win32::UI::Input::Pointer::{
    InitializeTouchInjection, InjectTouchInput, POINTER_FLAG_DOWN, POINTER_FLAG_INCONTACT,
    POINTER_FLAG_INRANGE, POINTER_FLAG_UP, POINTER_FLAG_UPDATE, POINTER_INFO, POINTER_TOUCH_INFO,
    TOUCH_FEEDBACK_DEFAULT,
};
use windows::Win32::UI::WindowsAndMessaging::PT_TOUCH;

const TOUCH_FLAG_NONE: u32 = 0x0000_0000;
const TOUCH_MASK_CONTACTAREA: u32 = 0x0000_0001;

pub struct VirtualTouchInjector {
    monitor_rect: RECT,
}

impl VirtualTouchInjector {
    pub fn new(device_name: &str) -> Result<Self> {
        unsafe {
            // Up to 10 simultaneous touch contacts on Windows 11
            let _ = InitializeTouchInjection(10, TOUCH_FEEDBACK_DEFAULT);
        }
        Ok(Self {
            monitor_rect: query_monitor_rect(device_name),
        })
    }

    pub fn refresh_rect(&mut self, device_name: &str) {
        self.monitor_rect = query_monitor_rect(device_name);
    }

    pub fn inject(&self, pointer_id: u8, action: TouchAction, x_norm: f32, y_norm: f32) {
        let w = (self.monitor_rect.right - self.monitor_rect.left) as f32;
        let h = (self.monitor_rect.bottom - self.monitor_rect.top) as f32;
        let px = self.monitor_rect.left + (x_norm.clamp(0.0, 1.0) * w) as i32;
        let py = self.monitor_rect.top + (y_norm.clamp(0.0, 1.0) * h) as i32;

        let flags = match action {
            TouchAction::Down => POINTER_FLAG_DOWN | POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT,
            TouchAction::Move => POINTER_FLAG_UPDATE | POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT,
            TouchAction::Up | TouchAction::Cancel => POINTER_FLAG_UP,
        };

        let mut contact: POINTER_TOUCH_INFO = unsafe { std::mem::zeroed() };
        contact.pointerInfo = POINTER_INFO {
            pointerType: PT_TOUCH,
            pointerId: pointer_id as u32,
            ptPixelLocation: POINT { x: px, y: py },
            pointerFlags: flags,
            ..Default::default()
        };
        contact.touchFlags = TOUCH_FLAG_NONE;
        contact.touchMask = if action == TouchAction::Up {
            0
        } else {
            TOUCH_MASK_CONTACTAREA
        };
        contact.rcContact = RECT {
            left: px - 4,
            top: py - 4,
            right: px + 4,
            bottom: py + 4,
        };

        unsafe {
            let _ = InjectTouchInput(&[contact]);
        }
    }
}

fn query_monitor_rect(device_name: &str) -> RECT {
    let wide: Vec<u16> = OsStr::new(device_name).encode_wide().chain(Some(0)).collect();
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
