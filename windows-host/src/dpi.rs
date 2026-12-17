use anyhow::{anyhow, Result};
use windows::Win32::Devices::Display::{
    DisplayConfigGetDeviceInfo, DisplayConfigSetDeviceInfo, GetDisplayConfigBufferSizes,
    QueryDisplayConfig, DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_DEVICE_INFO_TYPE,
    DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SOURCE_DEVICE_NAME,
    QDC_ONLY_ACTIVE_PATHS,
};
use windows::Win32::Foundation::LUID;

const DPI_STEPS_PERCENT: &[u16] = &[100, 125, 150, 175, 200, 225, 250, 300, 350, 400, 450, 500];
const DISPLAYCONFIG_DEVICE_INFO_GET_DPI_SCALE: i32 = -3;
const DISPLAYCONFIG_DEVICE_INFO_SET_DPI_SCALE: i32 = -4;

#[allow(dead_code)]
pub struct DpiApplyReport {
    pub requested: u16,
    pub applied: u16,
    pub min_allowed: u16,
    pub max_allowed: u16,
    pub recommended: u16,
}

#[repr(C)]
struct DisplayConfigSourceDpiScaleGet {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    min_scale_rel: i32,
    cur_scale_rel: i32,
    max_scale_rel: i32,
}

#[repr(C)]
struct DisplayConfigSourceDpiScaleSet {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    scale_rel: i32,
}

fn step_percent(idx: i32) -> u16 {
    let safe = idx.clamp(0, (DPI_STEPS_PERCENT.len() - 1) as i32) as usize;
    DPI_STEPS_PERCENT[safe]
}

fn query_dpi_scale(adapter_id: LUID, source_id: u32) -> Result<DisplayConfigSourceDpiScaleGet> {
    let mut get_dpi = DisplayConfigSourceDpiScaleGet {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_TYPE(DISPLAYCONFIG_DEVICE_INFO_GET_DPI_SCALE),
            size: std::mem::size_of::<DisplayConfigSourceDpiScaleGet>() as u32,
            adapterId: adapter_id,
            id: source_id,
        },
        min_scale_rel: 0,
        cur_scale_rel: 0,
        max_scale_rel: 0,
    };

    let status = unsafe { DisplayConfigGetDeviceInfo(&mut get_dpi.header) };
    if status != 0 {
        return Err(anyhow!("DisplayConfigGetDeviceInfo(-3) failed: {}", status));
    }
    Ok(get_dpi)
}

fn apply_dpi_rel(adapter_id: LUID, source_id: u32, scale_rel: i32) -> i32 {
    let mut set_dpi = DisplayConfigSourceDpiScaleSet {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_TYPE(DISPLAYCONFIG_DEVICE_INFO_SET_DPI_SCALE),
            size: std::mem::size_of::<DisplayConfigSourceDpiScaleSet>() as u32,
            adapterId: adapter_id,
            id: source_id,
        },
        scale_rel,
    };
    unsafe { DisplayConfigSetDeviceInfo(&mut set_dpi.header) }
}

/// Cambia la escala de fuentes/UI de Windows 11 únicamente para el monitor virtual indicado (ej. "\\.\DISPLAY2").
pub fn set_monitor_dpi_percent(target_gdi_device: &str, desired_percent: u16) -> Result<DpiApplyReport> {
    let (adapter_id, source_id) = find_source_ids_for_gdi_name(target_gdi_device)?;
    let get_dpi = query_dpi_scale(adapter_id, source_id)?;

    // min_scale_rel siempre corresponde al paso 100% en Windows 10/11
    let recommended_idx = (-get_dpi.min_scale_rel).max(0);
    let desired_idx = DPI_STEPS_PERCENT
        .iter()
        .position(|&p| p >= desired_percent)
        .unwrap_or(1) as i32;

    let max_step_rel = (DPI_STEPS_PERCENT.len() as i32 - 1) - recommended_idx;
    let unclamped_rel = (desired_idx - recommended_idx).clamp(get_dpi.min_scale_rel, max_step_rel);

    // 1) Intentar primero el paso exacto solicitado (en muchas builds Win11 SetDeviceInfo acepta > max_scale_rel)
    let status_unclamped = apply_dpi_rel(adapter_id, source_id, unclamped_rel);
    let mut after = query_dpi_scale(adapter_id, source_id).unwrap_or(DisplayConfigSourceDpiScaleGet {
        header: get_dpi.header,
        min_scale_rel: get_dpi.min_scale_rel,
        cur_scale_rel: unclamped_rel,
        max_scale_rel: get_dpi.max_scale_rel,
    });

    // 2) Si Windows rechazó salir de [min_scale_rel, max_scale_rel], aplicar el tope oficial permitido
    if status_unclamped != 0 || after.cur_scale_rel != unclamped_rel {
        let clamped_rel = unclamped_rel.clamp(get_dpi.min_scale_rel, get_dpi.max_scale_rel);
        let status_clamped = apply_dpi_rel(adapter_id, source_id, clamped_rel);
        if status_clamped != 0 && status_unclamped != 0 {
            return Err(anyhow!("DisplayConfigSetDeviceInfo(-4) failed: {}", status_clamped));
        }
        after = query_dpi_scale(adapter_id, source_id).unwrap_or(DisplayConfigSourceDpiScaleGet {
            header: get_dpi.header,
            min_scale_rel: get_dpi.min_scale_rel,
            cur_scale_rel: clamped_rel,
            max_scale_rel: get_dpi.max_scale_rel,
        });
    }

    Ok(DpiApplyReport {
        requested: desired_percent,
        applied: step_percent(recommended_idx + after.cur_scale_rel),
        min_allowed: step_percent(recommended_idx + get_dpi.min_scale_rel),
        max_allowed: step_percent(recommended_idx + get_dpi.max_scale_rel),
        recommended: step_percent(recommended_idx),
    })
}

/// Si Windows aplicó un DPI por encima de max_scale_rel y eso bloqueó DXGI, restaura el máximo oficial.
pub fn clamp_if_above_max(target_gdi_device: &str) -> Result<Option<DpiApplyReport>> {
    let (adapter_id, source_id) = find_source_ids_for_gdi_name(target_gdi_device)?;
    let get_dpi = query_dpi_scale(adapter_id, source_id)?;
    if get_dpi.cur_scale_rel <= get_dpi.max_scale_rel {
        return Ok(None);
    }
    let recommended_idx = (-get_dpi.min_scale_rel).max(0);
    let max_allowed = step_percent(recommended_idx + get_dpi.max_scale_rel);
    let rep = set_monitor_dpi_percent(target_gdi_device, max_allowed)?;
    Ok(Some(rep))
}

fn find_source_ids_for_gdi_name(target_gdi_device: &str) -> Result<(LUID, u32)> {
    unsafe {
        let mut path_count = 0u32;
        let mut mode_count = 0u32;
        GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count).ok()?;

        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
        QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut path_count,
            paths.as_mut_ptr(),
            &mut mode_count,
            modes.as_mut_ptr(),
            None,
        )
        .ok()?;

        for path in &paths[..path_count as usize] {
            let mut src_name = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: windows::Win32::Devices::Display::DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                    size: std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                    adapterId: path.sourceInfo.adapterId,
                    id: path.sourceInfo.id,
                },
                viewGdiDeviceName: [0; 32],
            };
            if DisplayConfigGetDeviceInfo(&mut src_name.header) == 0 {
                let gdi = String::from_utf16_lossy(&src_name.viewGdiDeviceName)
                    .trim_end_matches('\0')
                    .to_string();
                if gdi.eq_ignore_ascii_case(target_gdi_device) {
                    return Ok((path.sourceInfo.adapterId, path.sourceInfo.id));
                }
            }
        }
    }
    Err(anyhow!("CCD sourceId not found for {}", target_gdi_device))
}
