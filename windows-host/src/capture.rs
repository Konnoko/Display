use anyhow::{anyhow, Result};
use windows::core::Interface;
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Resource, ID3D11Texture2D,
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BOX, D3D11_CPU_ACCESS_READ,
    D3D11_CPU_ACCESS_WRITE, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE,
    D3D11_MAP_READ_WRITE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
    D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory1, IDXGIOutput1, IDXGIOutputDuplication,
    DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
    DXGI_OUTDUPL_POINTER_SHAPE_INFO, DXGI_OUTPUT_DESC,
};

const POINTER_SHAPE_MONOCHROME: u32 = 1;
const POINTER_SHAPE_COLOR: u32 = 2;
const POINTER_SHAPE_MASKED_COLOR: u32 = 4;
const PATCH_MAX_SIZE: u32 = 128;

pub enum CaptureOutcome {
    Frame(ID3D11Texture2D),
    Timeout,
    AccessLost,
}

#[derive(Clone)]
struct CursorShape {
    shape_type: u32,
    width: u32,
    height: u32,
    pitch: u32,
    hotspot_x: i32,
    hotspot_y: i32,
    data: Vec<u8>,
}

struct SurfaceCache {
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
    desktop_tex: ID3D11Texture2D,
    composite_tex: ID3D11Texture2D,
    patch_staging: ID3D11Texture2D,
}

pub struct DxgiMonitorCapturer {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    duplication: Option<IDXGIOutputDuplication>,
    cache: Option<SurfaceCache>,
    has_desktop_frame: bool,
    cursor_shape: Option<CursorShape>,
    cursor_pos: POINT,
    cursor_visible: bool,
    last_rendered_cursor_visible: bool,
    pub width: u32,
    pub height: u32,
}

impl DxgiMonitorCapturer {
    pub fn new(target_gdi_device: &str) -> Result<Self> {
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
            let mut adapter_idx = 0u32;

            while let Ok(adapter) = factory.EnumAdapters1(adapter_idx) {
                let mut out_idx = 0u32;
                while let Ok(output) = adapter.EnumOutputs(out_idx) {
                    let desc: DXGI_OUTPUT_DESC = output.GetDesc()?;
                    let name = String::from_utf16_lossy(&desc.DeviceName)
                        .trim_end_matches('\0')
                        .to_string();

                    if name.eq_ignore_ascii_case(target_gdi_device) {
                        let (device, context) = create_d3d11_device(&adapter)?;
                        let output1: IDXGIOutput1 = output.cast()?;
                        let duplication = output1.DuplicateOutput(&device)?;
                        let width = (desc.DesktopCoordinates.right - desc.DesktopCoordinates.left).max(0) as u32;
                        let height = (desc.DesktopCoordinates.bottom - desc.DesktopCoordinates.top).max(0) as u32;
                        if width == 0 || height == 0 {
                            return Err(anyhow!("Display {} has zero active dimensions", target_gdi_device));
                        }
                        let cache = create_surface_cache(&device, width, height, DXGI_FORMAT_B8G8R8A8_UNORM)?;
                        return Ok(Self {
                            device,
                            context,
                            duplication: Some(duplication),
                            cache: Some(cache),
                            has_desktop_frame: false,
                            cursor_shape: None,
                            cursor_pos: POINT { x: 0, y: 0 },
                            cursor_visible: false,
                            last_rendered_cursor_visible: false,
                            width,
                            height,
                        });
                    }
                    out_idx += 1;
                }
                adapter_idx += 1;
            }
        }
        Err(anyhow!("DXGI output not found for {}", target_gdi_device))
    }

    /// Libera la duplicación previa y la recrea tras DXGI_ERROR_ACCESS_LOST (devuelve true si cambió la resolución).
    pub fn recreate_duplication(&mut self, target_gdi_device: &str) -> Result<bool> {
        // Soltar primero el objeto anterior evita DXGI_ERROR_ACCESS_DENIED al llamar DuplicateOutput
        self.duplication = None;
        self.has_desktop_frame = false;
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
            let mut adapter_idx = 0u32;

            while let Ok(adapter) = factory.EnumAdapters1(adapter_idx) {
                let mut out_idx = 0u32;
                while let Ok(output) = adapter.EnumOutputs(out_idx) {
                    let desc: DXGI_OUTPUT_DESC = output.GetDesc()?;
                    let name = String::from_utf16_lossy(&desc.DeviceName)
                        .trim_end_matches('\0')
                        .to_string();

                    if name.eq_ignore_ascii_case(target_gdi_device) {
                        let new_w = (desc.DesktopCoordinates.right - desc.DesktopCoordinates.left).max(0) as u32;
                        let new_h = (desc.DesktopCoordinates.bottom - desc.DesktopCoordinates.top).max(0) as u32;
                        if new_w == 0 || new_h == 0 {
                            return Err(anyhow!("DXGI dimensions are zero during mode switch"));
                        }
                        let output1: IDXGIOutput1 = output.cast()?;
                        let dup = output1.DuplicateOutput(&self.device)?;
                        let dims_changed = new_w != self.width || new_h != self.height;
                        self.width = new_w;
                        self.height = new_h;
                        if dims_changed || self.cache.is_none() {
                            self.cache = Some(create_surface_cache(
                                &self.device,
                                new_w,
                                new_h,
                                DXGI_FORMAT_B8G8R8A8_UNORM,
                            )?);
                        }
                        self.duplication = Some(dup);
                        return Ok(dims_changed);
                    }
                    out_idx += 1;
                }
                adapter_idx += 1;
            }
        }
        Err(anyhow!("DXGI output not available yet for {}", target_gdi_device))
    }

    /// Adquiere un frame si cambió el escritorio o se movió el cursor en este monitor (VFR: ahorra NVENC y VRAM).
    pub fn acquire_changed_texture(&mut self, timeout_ms: u32) -> Result<CaptureOutcome> {
        unsafe {
            let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut resource = None;
            let status = match self.duplication.as_ref() {
                Some(dup) => dup.AcquireNextFrame(timeout_ms, &mut frame_info, &mut resource),
                None => return Ok(CaptureOutcome::AccessLost),
            };

            match status {
                Ok(()) => {
                    let mouse_changed = frame_info.LastMouseUpdateTime != 0;
                    let desktop_changed = frame_info.LastPresentTime != 0
                        || frame_info.AccumulatedFrames > 0
                        || !self.has_desktop_frame;

                    if mouse_changed {
                        self.cursor_visible = frame_info.PointerPosition.Visible.as_bool();
                        self.cursor_pos = frame_info.PointerPosition.Position;
                        if frame_info.PointerShapeBufferSize > 0 {
                            if let Some(dup) = self.duplication.as_ref() {
                                let req = frame_info.PointerShapeBufferSize;
                                let mut buf = vec![0u8; req as usize];
                                let mut needed = 0u32;
                                let mut shape_info = DXGI_OUTDUPL_POINTER_SHAPE_INFO::default();
                                if dup
                                    .GetFramePointerShape(
                                        req,
                                        buf.as_mut_ptr() as *mut std::ffi::c_void,
                                        &mut needed,
                                        &mut shape_info,
                                    )
                                    .is_ok()
                                {
                                    self.cursor_shape = Some(CursorShape {
                                        shape_type: shape_info.Type,
                                        width: shape_info.Width,
                                        height: shape_info.Height,
                                        pitch: shape_info.Pitch,
                                        hotspot_x: shape_info.HotSpot.x,
                                        hotspot_y: shape_info.HotSpot.y,
                                        data: buf,
                                    });
                                }
                            }
                        }
                    }

                    if desktop_changed {
                        if let Some(res) = resource {
                            let tex: ID3D11Texture2D = res.cast()?;
                            let mut desc = D3D11_TEXTURE2D_DESC::default();
                            tex.GetDesc(&mut desc);
                            let needs_realloc = match self.cache.as_ref() {
                                Some(c) => {
                                    c.width != desc.Width
                                        || c.height != desc.Height
                                        || c.format != desc.Format
                                }
                                None => true,
                            };
                            if needs_realloc {
                                self.cache = Some(create_surface_cache(
                                    &self.device,
                                    desc.Width,
                                    desc.Height,
                                    desc.Format,
                                )?);
                            }
                            if let Some(cache) = self.cache.as_ref() {
                                let dst_res: ID3D11Resource = cache.desktop_tex.cast()?;
                                let src_res: ID3D11Resource = tex.cast()?;
                                self.context.CopyResource(&dst_res, &src_res);
                                self.has_desktop_frame = true;
                            }
                        }
                    }

                    // Liberamos la superficie DXGI de inmediato; ya tenemos nuestra copia propia en VRAM
                    if let Some(ref dup) = self.duplication {
                        let _ = dup.ReleaseFrame();
                    }

                    let cursor_needs_frame =
                        mouse_changed && (self.cursor_visible || self.last_rendered_cursor_visible);
                    if !self.has_desktop_frame || (!desktop_changed && !cursor_needs_frame) {
                        return Ok(CaptureOutcome::Timeout);
                    }

                    self.last_rendered_cursor_visible = self.cursor_visible;
                    let out_tex = self.compose_output_texture()?;
                    Ok(CaptureOutcome::Frame(out_tex))
                }
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => Ok(CaptureOutcome::Timeout),
                Err(e)
                    if e.code() == DXGI_ERROR_ACCESS_LOST
                        || e.code().0 == (0x887A_0022u32 as i32) // DXGI_ERROR_ACCESS_DENIED (Snipping / ALT+SHIFT+S overlay)
                        || e.code().0 == (0x887A_0001u32 as i32) // DXGI_ERROR_INVALID_CALL
                        || e.code().0 == (0x887A_0007u32 as i32) // DXGI_ERROR_DEVICE_RESET
                        || e.code().0 == (0x8007_0005u32 as i32) // E_ACCESSDENIED
                =>
                {
                    self.duplication = None;
                    self.has_desktop_frame = false;
                    Ok(CaptureOutcome::AccessLost)
                }
                Err(e) => Err(e.into()),
            }
        }
    }

    /// Recompone el último frame de escritorio ya copiado (sin adquirir uno nuevo).
    /// Sirve para reenviar el estado final cuando se saltaron frames por red lenta.
    pub fn compose_latest(&self) -> Result<ID3D11Texture2D> {
        if !self.has_desktop_frame {
            return Err(anyhow!("Aún no hay frame de escritorio"));
        }
        unsafe { self.compose_output_texture() }
    }

    pub fn release_frame(&self) {
        // La superficie DXGI ya se libera inmediatamente después de copiarla a desktop_tex
    }

    unsafe fn compose_output_texture(&self) -> Result<ID3D11Texture2D> {
        let cache = self
            .cache
            .as_ref()
            .ok_or_else(|| anyhow!("Texture cache not initialized"))?;

        if !self.cursor_visible {
            return Ok(cache.desktop_tex.clone());
        }

        let fallback;
        let shape = match self.cursor_shape.as_ref() {
            Some(s) => s,
            None => {
                fallback = fallback_arrow_shape();
                &fallback
            }
        };

        let (cur_w, cur_h) = if shape.shape_type == POINTER_SHAPE_MONOCHROME {
            (shape.width, shape.height / 2)
        } else {
            (shape.width, shape.height)
        };
        if cur_w == 0 || cur_h == 0 {
            return Ok(cache.desktop_tex.clone());
        }

        let draw_x = self.cursor_pos.x - shape.hotspot_x;
        let draw_y = self.cursor_pos.y - shape.hotspot_y;
        let dst_left = draw_x.max(0);
        let dst_top = draw_y.max(0);
        let dst_right = (draw_x + cur_w as i32).min(cache.width as i32);
        let dst_bottom = (draw_y + cur_h as i32).min(cache.height as i32);
        if dst_right <= dst_left || dst_bottom <= dst_top {
            return Ok(cache.desktop_tex.clone());
        }

        let src_off_x = (dst_left - draw_x).max(0) as u32;
        let src_off_y = (dst_top - draw_y).max(0) as u32;
        if src_off_x >= cur_w || src_off_y >= cur_h {
            return Ok(cache.desktop_tex.clone());
        }
        let copy_w = ((dst_right - dst_left) as u32).min(PATCH_MAX_SIZE);
        let copy_h = ((dst_bottom - dst_top) as u32).min(PATCH_MAX_SIZE);

        let desktop_res: ID3D11Resource = cache.desktop_tex.cast()?;
        let composite_res: ID3D11Resource = cache.composite_tex.cast()?;
        let patch_res: ID3D11Resource = cache.patch_staging.cast()?;

        self.context.CopyResource(&composite_res, &desktop_res);

        let src_box = D3D11_BOX {
            left: dst_left as u32,
            top: dst_top as u32,
            front: 0,
            right: dst_left as u32 + copy_w,
            bottom: dst_top as u32 + copy_h,
            back: 1,
        };
        self.context.CopySubresourceRegion(
            &patch_res,
            0,
            0,
            0,
            0,
            &desktop_res,
            0,
            Some(&src_box),
        );

        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        self.context
            .Map(&patch_res, 0, D3D11_MAP_READ_WRITE, 0, Some(&mut mapped))?;

        for row in 0..copy_h {
            let dst_row = std::slice::from_raw_parts_mut(
                (mapped.pData as *mut u8).add((row * mapped.RowPitch) as usize),
                (copy_w * 4) as usize,
            );
            let sy = src_off_y + row;
            for col in 0..copy_w {
                let sx = src_off_x + col;
                let dst_px = &mut dst_row[(col * 4) as usize..(col * 4 + 4) as usize];
                blend_cursor_pixel(dst_px, shape, sx, sy, cur_h);
            }
        }

        self.context.Unmap(&patch_res, 0);

        let patch_box = D3D11_BOX {
            left: 0,
            top: 0,
            front: 0,
            right: copy_w,
            bottom: copy_h,
            back: 1,
        };
        self.context.CopySubresourceRegion(
            &composite_res,
            0,
            dst_left as u32,
            dst_top as u32,
            0,
            &patch_res,
            0,
            Some(&patch_box),
        );

        Ok(cache.composite_tex.clone())
    }
}

fn blend_cursor_pixel(dst: &mut [u8], shape: &CursorShape, sx: u32, sy: u32, cur_h: u32) {
    match shape.shape_type {
        POINTER_SHAPE_COLOR => {
            let idx = (sy * shape.pitch + sx * 4) as usize;
            if let Some(src) = shape.data.get(idx..idx + 4) {
                let a = src[3] as u32;
                if a == 255 {
                    dst[0] = src[0];
                    dst[1] = src[1];
                    dst[2] = src[2];
                } else if a > 0 {
                    let inv_a = 255 - a;
                    dst[0] = (src[0] as u32 + (dst[0] as u32 * inv_a + 127) / 255).min(255) as u8;
                    dst[1] = (src[1] as u32 + (dst[1] as u32 * inv_a + 127) / 255).min(255) as u8;
                    dst[2] = (src[2] as u32 + (dst[2] as u32 * inv_a + 127) / 255).min(255) as u8;
                }
            }
        }
        POINTER_SHAPE_MASKED_COLOR => {
            let idx = (sy * shape.pitch + sx * 4) as usize;
            if let Some(src) = shape.data.get(idx..idx + 4) {
                if src[3] == 0 {
                    dst[0] = src[0];
                    dst[1] = src[1];
                    dst[2] = src[2];
                } else {
                    dst[0] ^= src[0];
                    dst[1] ^= src[1];
                    dst[2] ^= src[2];
                }
            }
        }
        POINTER_SHAPE_MONOCHROME => {
            let and_idx = (sy * shape.pitch + (sx / 8)) as usize;
            let xor_idx = ((sy + cur_h) * shape.pitch + (sx / 8)) as usize;
            let mask = 0x80u8 >> (sx & 7);
            let and_bit = shape.data.get(and_idx).map_or(true, |b| (b & mask) != 0);
            let xor_bit = shape.data.get(xor_idx).map_or(false, |b| (b & mask) != 0);
            match (and_bit, xor_bit) {
                (false, false) => {
                    dst[0] = 0;
                    dst[1] = 0;
                    dst[2] = 0;
                }
                (false, true) => {
                    dst[0] = 255;
                    dst[1] = 255;
                    dst[2] = 255;
                }
                (true, true) => {
                    dst[0] ^= 0xFF;
                    dst[1] ^= 0xFF;
                    dst[2] ^= 0xFF;
                }
                (true, false) => {}
            }
        }
        _ => {}
    }
}

fn fallback_arrow_shape() -> CursorShape {
    // Flecha blanca 12x18 con borde negro por si Windows aún no envió PointerShapeBufferSize
    #[rustfmt::skip]
    const ROWS: [&[u8; 12]; 18] = [
        b"K...........",
        b"KK..........",
        b"KWK.........",
        b"KWWK........",
        b"KWWWK.......",
        b"KWWWWK......",
        b"KWWWWWK.....",
        b"KWWWWWWK....",
        b"KWWWWWWWK...",
        b"KWWWWWWWWK..",
        b"KWWWWWWWWWK.",
        b"KWWWWWWKKKKK",
        b"KWWKWWK.....",
        b"KWK.KWWK....",
        b"KK..KWWK....",
        b"K....KWWK...",
        b".....KWWK...",
        b"......KK....",
    ];
    let mut data = Vec::with_capacity(12 * 18 * 4);
    for row in ROWS {
        for &ch in row {
            match ch {
                b'K' => data.extend_from_slice(&[0, 0, 0, 255]),
                b'W' => data.extend_from_slice(&[255, 255, 255, 255]),
                _ => data.extend_from_slice(&[0, 0, 0, 0]),
            }
        }
    }
    CursorShape {
        shape_type: POINTER_SHAPE_COLOR,
        width: 12,
        height: 18,
        pitch: 12 * 4,
        hotspot_x: 0,
        hotspot_y: 0,
        data,
    }
}

fn create_surface_cache(
    device: &ID3D11Device,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
) -> Result<SurfaceCache> {
    unsafe {
        let gpu_desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut desktop_opt = None;
        device.CreateTexture2D(&gpu_desc, None, Some(&mut desktop_opt))?;
        let mut comp_opt = None;
        device.CreateTexture2D(&gpu_desc, None, Some(&mut comp_opt))?;

        let staging_desc = D3D11_TEXTURE2D_DESC {
            Width: PATCH_MAX_SIZE,
            Height: PATCH_MAX_SIZE,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: (D3D11_CPU_ACCESS_READ | D3D11_CPU_ACCESS_WRITE).0 as u32,
            MiscFlags: 0,
        };
        let mut staging_opt = None;
        device.CreateTexture2D(&staging_desc, None, Some(&mut staging_opt))?;

        Ok(SurfaceCache {
            width,
            height,
            format,
            desktop_tex: desktop_opt.unwrap(),
            composite_tex: comp_opt.unwrap(),
            patch_staging: staging_opt.unwrap(),
        })
    }
}

fn create_d3d11_device(adapter: &IDXGIAdapter1) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    unsafe {
        let mut device = None;
        let mut context = None;
        D3D11CreateDevice(
            adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            None,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
        Ok((device.unwrap(), context.unwrap()))
    }
}
