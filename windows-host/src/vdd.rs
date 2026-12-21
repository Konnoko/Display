use anyhow::{anyhow, Context, Result};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;
use windows::core::{GUID, PCWSTR};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW,
    SetupDiGetDeviceInterfaceDetailW, DIGCF_DEVICEINTERFACE, DIGCF_PRESENT,
    SP_DEVICE_INTERFACE_DATA, SP_DEVICE_INTERFACE_DETAIL_DATA_W,
};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_IO_PENDING, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
    POINTL,
};
use windows::Win32::Graphics::Gdi::{
    ChangeDisplaySettingsExW, EnumDisplayDevicesW, EnumDisplaySettingsW, CDS_NORESET,
    CDS_UPDATEREGISTRY, DEVMODEW, DISP_CHANGE, DISPLAY_DEVICEW,
    DISPLAY_DEVICE_ATTACHED_TO_DESKTOP, DM_DISPLAYFREQUENCY, DM_DISPLAYORIENTATION,
    DM_PELSHEIGHT, DM_PELSWIDTH, DM_POSITION, ENUM_CURRENT_SETTINGS, ENUM_REGISTRY_SETTINGS,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE,
    OPEN_EXISTING,
};
use windows::Win32::System::IO::{DeviceIoControl, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Threading::CreateEventW;

// Official Parsec Virtual Display Driver (nomi-san/parsec-vdd) interface GUID & IOCTLs
const PARSEC_VDD_GUID: GUID = GUID::from_u128(0x00b41627_04c4_429e_a26e_0265cf50c8fa);
const IOCTL_VDD_ADD: u32 = 0x0022_E004;
const IOCTL_VDD_REMOVE: u32 = 0x0022_A008; // FILE_WRITE_ACCESS (fixed from 0x0022_E008)
const IOCTL_VDD_UPDATE: u32 = 0x0022_A00C;

const DISPLAY_DEVICE_PRIMARY_FLAG: u32 = 0x0000_0004;

// Singleton slot tracking the currently active Parsec VDD monitor so rapid reconnects never stack displays
#[derive(Clone)]
#[allow(dead_code)]
struct ActiveVddSlot {
    handle_raw: isize,
    display_index: u32,
    device_name: String,
}

static ACTIVE_VDD: OnceLock<Mutex<Option<ActiveVddSlot>>> = OnceLock::new();

fn active_vdd_slot() -> &'static Mutex<Option<ActiveVddSlot>> {
    ACTIVE_VDD.get_or_init(|| Mutex::new(None))
}

pub struct VirtualMonitor {
    handle: Option<HANDLE>,
    display_index: Option<u32>,
    pub device_name: String,
}

impl VirtualMonitor {
    /// Attaches a single virtual display on demand or reuses an already-attached one.
    /// Prevents duplicate virtual monitors when disconnecting and reconnecting rapidly.
    pub fn attach_or_find(width: u32, height: u32, refresh_hz: u32) -> Result<Self> {
        // 1) If a previous Parsec VDD handle is still held or wasn't cleared yet, remove/reuse cleanly
        if let Ok(mut guard) = active_vdd_slot().lock() {
            if let Some(prev) = guard.take() {
                let prev_handle = HANDLE(prev.handle_raw as *mut core::ffi::c_void);
                let _ = remove_parsec_display(prev_handle, prev.display_index);
                unsafe {
                    let _ = CloseHandle(prev_handle);
                }
                thread::sleep(Duration::from_millis(180));
            }
        }

        // 2) Check if an attached virtual display already exists in Windows before calling IOCTL_VDD_ADD
        if let Some(existing_attached) = find_attached_virtual_display_device_name() {
            crate::tray_ui::push_log(&format!(
                "Reusing active virtual display {} (singleton guard).",
                existing_attached
            ));
            let mut vm = Self {
                handle: None,
                display_index: None,
                device_name: existing_attached,
            };
            vm.set_resolution(width, height, refresh_hz)?;
            return Ok(vm);
        }

        // 3) Create a single Parsec VDD display
        match open_parsec_vdd_device() {
            Ok(handle) => {
                // If an orphaned slot 0 exists from a prior crash, try removing slot 0..3 first?
                // Only add one display when none is attached in Windows.
                let in_buf = [0u8; 32];
                let mut out_buf = [0u8; 4];
                vdd_ioctl(handle, IOCTL_VDD_ADD, &in_buf, Some(&mut out_buf))
                    .context("Failed to add virtual display in Parsec VDD (IOCTL_VDD_ADD)")?;

                let display_index = u32::from_le_bytes(out_buf);
                let _ = vdd_ioctl(handle, IOCTL_VDD_UPDATE, &in_buf, None);

                let mut device_name = None;
                for _ in 0..10 {
                    thread::sleep(Duration::from_millis(220));
                    if let Some(name) = find_virtual_display_device_name() {
                        device_name = Some(name);
                        break;
                    }
                }

                let device_name = match device_name {
                    Some(name) => name,
                    None => {
                        let _ = remove_parsec_display(handle, display_index);
                        unsafe {
                            let _ = CloseHandle(handle);
                        }
                        return Err(anyhow!(
                            "Parsec VDD added display #{} but Windows did not expose it in time",
                            display_index
                        ));
                    }
                };

                if let Ok(mut guard) = active_vdd_slot().lock() {
                    *guard = Some(ActiveVddSlot {
                        handle_raw: handle.0 as isize,
                        display_index,
                        device_name: device_name.clone(),
                    });
                }

                let mut vm = Self {
                    handle: Some(handle),
                    display_index: Some(display_index),
                    device_name,
                };
                vm.set_resolution(width, height, refresh_hz)?;
                return Ok(vm);
            }
            Err(e) => {
                crate::tray_ui::push_log(&format!("Parsec VDD notice: {:#}", e));
            }
        }

        // 4) Automatic fallback to existing MttVDD or SudoVDA virtual display
        let device_name = find_virtual_display_device_name().ok_or_else(|| {
            anyhow!(
                "No virtual display driver detected. Install Parsec VDD (winget install -e --id Parsec.ParsecVDD) or Virtual-Display-Driver (MttVDD) / SudoVDA."
            )
        })?;

        let mut vm = Self {
            handle: None,
            display_index: None,
            device_name,
        };
        vm.set_resolution(width, height, refresh_hz)?;
        Ok(vm)
    }

    /// Lanza un hilo dedicado que mantiene vivo el Parsec VDD (ping cada 100 ms) hasta que `stop` sea true.
    /// Así el monitor virtual no depende de que el hilo de captura/codificación/envío siga respondiendo.
    /// Devuelve None si el driver activo no usa handle propio (MttVDD / SudoVDA).
    pub fn spawn_keepalive(&self, stop: Arc<AtomicBool>) -> Option<thread::JoinHandle<()>> {
        let raw = self.handle?.0 as isize;
        Some(thread::spawn(move || {
            let in_buf = [0u8; 32];
            while !stop.load(Ordering::Relaxed) {
                let handle = HANDLE(raw as *mut core::ffi::c_void);
                let _ = vdd_ioctl(handle, IOCTL_VDD_UPDATE, &in_buf, None);
                thread::sleep(Duration::from_millis(100));
            }
        }))
    }

    /// Keeps the Parsec VDD virtual display alive (call every ~100ms).
    pub fn ping_keepalive(&self) {
        if let Some(handle) = self.handle {
            let in_buf = [0u8; 32];
            let _ = vdd_ioctl(handle, IOCTL_VDD_UPDATE, &in_buf, None);
        }
    }

    /// Sets virtual display resolution and aligns it seamlessly to the right edge of the primary monitor.
    pub fn set_resolution(&mut self, width: u32, height: u32, refresh_hz: u32) -> Result<()> {
        let wide_name: Vec<u16> = OsStr::new(&self.device_name)
            .encode_wide()
            .chain(Some(0))
            .collect();

        let mut dm: DEVMODEW = unsafe { std::mem::zeroed() };
        dm.dmSize = std::mem::size_of::<DEVMODEW>() as u16;

        let ok = unsafe {
            EnumDisplaySettingsW(PCWSTR(wide_name.as_ptr()), ENUM_CURRENT_SETTINGS, &mut dm)
                .as_bool()
                || EnumDisplaySettingsW(PCWSTR(wide_name.as_ptr()), ENUM_REGISTRY_SETTINGS, &mut dm)
                    .as_bool()
        };

        if !ok {
            dm.dmBitsPerPel = 32;
            dm.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY | DM_POSITION;
        }

        let (primary_right, primary_top) = primary_monitor_right_edge_and_top();
        let mut target_w = width;
        let mut target_h = height;

        let mut res = apply_mode(
            &wide_name,
            &mut dm,
            target_w,
            target_h,
            refresh_hz,
            primary_right,
            primary_top,
        );

        if res.0 == -2 && (width != 1280 || height != 800) {
            crate::tray_ui::push_log(&format!(
                "Driver rejected {}x{} (DISP_CHANGE_BADMODE). Falling back to 1280x800.",
                width, height
            ));
            target_w = 1280;
            target_h = 800;
            res = apply_mode(
                &wide_name,
                &mut dm,
                target_w,
                target_h,
                refresh_hz,
                primary_right,
                primary_top,
            );
        }

        if res.0 != 0 {
            return Err(anyhow!(
                "ChangeDisplaySettingsExW failed with code {} for {}x{}",
                res.0,
                target_w,
                target_h
            ));
        }

        unsafe {
            ChangeDisplaySettingsExW(PCWSTR::null(), None, None, Default::default(), None);
        }
        Ok(())
    }
}

impl Drop for VirtualMonitor {
    fn drop(&mut self) {
        if let (Some(handle), Some(idx)) = (self.handle.take(), self.display_index.take()) {
            let _ = remove_parsec_display(handle, idx);
            if let Ok(mut guard) = active_vdd_slot().lock() {
                if guard
                    .as_ref()
                    .map_or(false, |s| s.handle_raw == handle.0 as isize)
                {
                    *guard = None;
                }
            }
            unsafe {
                let _ = CloseHandle(handle);
                ChangeDisplaySettingsExW(PCWSTR::null(), None, None, Default::default(), None);
            }
            thread::sleep(Duration::from_millis(120));
        }
    }
}

fn remove_parsec_display(handle: HANDLE, idx: u32) -> Result<()> {
    // Parsec VDD expects big-endian u16 monitor index at bytes 0..2 (byte 0 = 0x00, byte 1 = index 0..15)
    let mut in_buf = [0u8; 32];
    let idx_u16 = (idx as u16).to_be_bytes();
    in_buf[0] = idx_u16[0];
    in_buf[1] = idx_u16[1];
    vdd_ioctl(handle, IOCTL_VDD_REMOVE, &in_buf, None)?;
    let ping_buf = [0u8; 32];
    let _ = vdd_ioctl(handle, IOCTL_VDD_UPDATE, &ping_buf, None);
    Ok(())
}

fn vdd_ioctl(
    handle: HANDLE,
    code: u32,
    in_buf: &[u8],
    out_buf: Option<&mut [u8]>,
) -> Result<u32> {
    unsafe {
        let event = CreateEventW(None, true, false, None)?;
        let mut overlapped = OVERLAPPED {
            hEvent: event,
            ..Default::default()
        };
        let mut returned = 0u32;
        let (out_ptr, out_len) = match out_buf {
            Some(buf) => (Some(buf.as_mut_ptr() as *mut _), buf.len() as u32),
            None => (None, 0),
        };
        let res = DeviceIoControl(
            handle,
            code,
            Some(in_buf.as_ptr() as *const _),
            in_buf.len() as u32,
            out_ptr,
            out_len,
            Some(&mut returned),
            Some(&mut overlapped),
        );
        let wait_res = match res {
            Ok(()) => Ok(()),
            Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => {
                GetOverlappedResult(handle, &overlapped, &mut returned, true)
            }
            Err(e) => Err(e),
        };
        let _ = CloseHandle(event);
        wait_res?;
        Ok(returned)
    }
}

fn apply_mode(
    wide_name: &[u16],
    dm: &mut DEVMODEW,
    width: u32,
    height: u32,
    refresh_hz: u32,
    primary_right: i32,
    primary_top: i32,
) -> DISP_CHANGE {
    dm.dmFields =
        DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY | DM_POSITION | DM_DISPLAYORIENTATION;
    dm.dmPelsWidth = width;
    dm.dmPelsHeight = height;
    dm.dmDisplayFrequency = refresh_hz;
    dm.Anonymous1.Anonymous2.dmPosition = POINTL {
        x: primary_right,
        y: primary_top,
    };
    unsafe {
        ChangeDisplaySettingsExW(
            PCWSTR(wide_name.as_ptr()),
            Some(dm),
            None,
            CDS_UPDATEREGISTRY | CDS_NORESET,
            None,
        )
    }
}

fn open_parsec_vdd_device() -> Result<HANDLE> {
    unsafe {
        let dev_info = SetupDiGetClassDevsW(
            Some(&PARSEC_VDD_GUID),
            PCWSTR::null(),
            None,
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        )?;

        let mut iface_data = SP_DEVICE_INTERFACE_DATA {
            cbSize: std::mem::size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
            ..Default::default()
        };

        let found = SetupDiEnumDeviceInterfaces(dev_info, None, &PARSEC_VDD_GUID, 0, &mut iface_data);
        if found.is_err() {
            let _ = SetupDiDestroyDeviceInfoList(dev_info);
            return Err(anyhow!("Parsec VDD device interface not found"));
        }

        let mut required_size = 0u32;
        let _ = SetupDiGetDeviceInterfaceDetailW(
            dev_info,
            &iface_data,
            None,
            0,
            Some(&mut required_size),
            None,
        );
        if required_size == 0 {
            let _ = SetupDiDestroyDeviceInfoList(dev_info);
            return Err(anyhow!("Failed to query Parsec VDD device path"));
        }

        let mut buffer = vec![0u8; required_size as usize];
        let detail = &mut *(buffer.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W);
        detail.cbSize = std::mem::size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;

        SetupDiGetDeviceInterfaceDetailW(
            dev_info,
            &iface_data,
            Some(detail),
            required_size,
            None,
            None,
        )?;

        let path_ptr = detail.DevicePath.as_ptr();
        let handle = CreateFileW(
            PCWSTR(path_ptr),
            GENERIC_READ.0 | GENERIC_WRITE.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OVERLAPPED,
            None,
        )?;
        let _ = SetupDiDestroyDeviceInfoList(dev_info);

        if handle == INVALID_HANDLE_VALUE {
            return Err(anyhow!("Could not open Parsec VDD device handle"));
        }

        Ok(handle)
    }
}

pub fn find_attached_virtual_display_device_name() -> Option<String> {
    unsafe {
        let mut idx = 0u32;
        loop {
            let mut dd: DISPLAY_DEVICEW = std::mem::zeroed();
            dd.cb = std::mem::size_of::<DISPLAY_DEVICEW>() as u32;
            if !EnumDisplayDevicesW(PCWSTR::null(), idx, &mut dd, 0).as_bool() {
                break;
            }
            let adapter = String::from_utf16_lossy(&dd.DeviceString)
                .trim_end_matches('\0')
                .to_lowercase();
            let is_virtual = adapter.contains("parsec")
                || adapter.contains("sudovda")
                || adapter.contains("virtual display")
                || adapter.contains("mtt");
            if is_virtual && (dd.StateFlags & DISPLAY_DEVICE_ATTACHED_TO_DESKTOP) != 0 {
                let name = String::from_utf16_lossy(&dd.DeviceName)
                    .trim_end_matches('\0')
                    .to_string();
                return Some(name);
            }
            idx += 1;
        }
        None
    }
}

pub fn find_virtual_display_device_name() -> Option<String> {
    if let Some(attached) = find_attached_virtual_display_device_name() {
        return Some(attached);
    }
    unsafe {
        let mut idx = 0u32;
        loop {
            let mut dd: DISPLAY_DEVICEW = std::mem::zeroed();
            dd.cb = std::mem::size_of::<DISPLAY_DEVICEW>() as u32;
            if !EnumDisplayDevicesW(PCWSTR::null(), idx, &mut dd, 0).as_bool() {
                break;
            }
            let adapter = String::from_utf16_lossy(&dd.DeviceString)
                .trim_end_matches('\0')
                .to_lowercase();
            let is_virtual = adapter.contains("parsec")
                || adapter.contains("sudovda")
                || adapter.contains("virtual display")
                || adapter.contains("mtt");
            if is_virtual {
                let name = String::from_utf16_lossy(&dd.DeviceName)
                    .trim_end_matches('\0')
                    .to_string();
                return Some(name);
            }
            idx += 1;
        }
        None
    }
}

fn primary_monitor_right_edge_and_top() -> (i32, i32) {
    unsafe {
        let mut idx = 0u32;
        loop {
            let mut dd: DISPLAY_DEVICEW = std::mem::zeroed();
            dd.cb = std::mem::size_of::<DISPLAY_DEVICEW>() as u32;
            if !EnumDisplayDevicesW(PCWSTR::null(), idx, &mut dd, 0).as_bool() {
                break;
            }
            if (dd.StateFlags & DISPLAY_DEVICE_PRIMARY_FLAG) != 0 {
                let mut dm: DEVMODEW = std::mem::zeroed();
                dm.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
                if EnumDisplaySettingsW(
                    PCWSTR(dd.DeviceName.as_ptr()),
                    ENUM_CURRENT_SETTINGS,
                    &mut dm,
                )
                .as_bool()
                {
                    let x = dm.Anonymous1.Anonymous2.dmPosition.x;
                    let y = dm.Anonymous1.Anonymous2.dmPosition.y;
                    return (x + dm.dmPelsWidth as i32, y);
                }
            }
            idx += 1;
        }

        let mut dm: DEVMODEW = std::mem::zeroed();
        dm.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
        if EnumDisplaySettingsW(PCWSTR::null(), ENUM_CURRENT_SETTINGS, &mut dm).as_bool() {
            let x = dm.Anonymous1.Anonymous2.dmPosition.x;
            let y = dm.Anonymous1.Anonymous2.dmPosition.y;
            return (x + dm.dmPelsWidth as i32, y);
        }
    }
    (1920, 0)
}
