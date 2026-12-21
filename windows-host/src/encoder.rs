use anyhow::{anyhow, Result};
use std::mem::ManuallyDrop;
use std::time::{Duration, Instant};
use windows::core::{Interface, HRESULT};
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, ID3D11DeviceContext, ID3D11Resource, ID3D11Texture2D, ID3D11VideoContext,
    ID3D11VideoDevice, ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator,
    ID3D11VideoProcessorInputView, ID3D11VideoProcessorOutputView, D3D11_BIND_RENDER_TARGET,
    D3D11_TEX2D_VPIV, D3D11_TEX2D_VPOV, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
    D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_STREAM, D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
    D3D11_VPIV_DIMENSION_TEXTURE2D, D3D11_VPOV_DIMENSION_TEXTURE2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC};
use windows::Win32::Media::MediaFoundation::{
    IMFActivate, IMFDXGIDeviceManager, IMFMediaBuffer, IMFMediaEventGenerator, IMFSample,
    IMFTransform, MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS, MFCreateDXGIDeviceManager,
    MFCreateDXGISurfaceBuffer, MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample, MFStartup,
    MFTEnumEx, MFT_ENUM_FLAG_HARDWARE, MFT_ENUM_FLAG_SORTANDFILTER,
    MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_START_OF_STREAM,
    MFT_OUTPUT_DATA_BUFFER, MFT_REGISTER_TYPE_INFO, MFVideoFormat_H264,
    MFVideoFormat_NV12, MF_API_VERSION, MF_EVENT_FLAG_NO_WAIT, MF_E_TRANSFORM_NEED_MORE_INPUT,
    MF_LOW_LATENCY, MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE,
    MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_TRANSFORM_ASYNC, MF_TRANSFORM_ASYNC_UNLOCK,
    MFMediaType_Video,
};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

const ME_TRANSFORM_NEED_INPUT: u32 = 601;
const ME_TRANSFORM_HAVE_OUTPUT: u32 = 602;
const MFT_STREAM_PROVIDES_SAMPLES: u32 = 0x0000_0100;
const MFT_STREAM_CAN_PROVIDE_SAMPLES: u32 = 0x0000_0200;
const MF_E_NO_EVENTS: HRESULT = HRESULT(0xC00D_3E80_u32 as i32);

pub struct HardwareH264Encoder {
    mft: IMFTransform,
    event_gen: Option<IMFMediaEventGenerator>,
    mft_provides_samples: bool,
    out_buf_size: u32,
    pending_need_input: u32,
    pending_have_output: u32,
    _dxgi_mgr: IMFDXGIDeviceManager,
    video_device: ID3D11VideoDevice,
    video_context: ID3D11VideoContext,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    output_view: ID3D11VideoProcessorOutputView,
    nv12_tex: ID3D11Texture2D,
    start_instant: std::time::Instant,
}

impl HardwareH264Encoder {
    /// Inicializa un MFT hardware H.264 (NVENC en RTX 3050 / QuickSync en iGPU) ligado al mismo ID3D11Device.
    pub fn new(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        width: u32,
        height: u32,
        fps: u32,
        bitrate_bps: u32,
    ) -> Result<Self> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_API_VERSION, 0)?;

            let mut reset_token = 0u32;
            let mut dxgi_mgr: Option<IMFDXGIDeviceManager> = None;
            MFCreateDXGIDeviceManager(&mut reset_token, &mut dxgi_mgr)?;
            let dxgi_mgr = dxgi_mgr.ok_or_else(|| anyhow!("No se pudo crear IMFDXGIDeviceManager"))?;
            dxgi_mgr.ResetDevice(device, reset_token)?;

            let out_type = MFT_REGISTER_TYPE_INFO {
                guidMajorType: MFMediaType_Video,
                guidSubtype: MFVideoFormat_H264,
            };

            let mut activates_ptr: *mut Option<IMFActivate> = std::ptr::null_mut();
            let mut count = 0u32;
            MFTEnumEx(
                windows::Win32::Media::MediaFoundation::MFT_CATEGORY_VIDEO_ENCODER,
                MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
                None,
                Some(&out_type),
                &mut activates_ptr,
                &mut count,
            )?;

            if count == 0 || activates_ptr.is_null() {
                return Err(anyhow!("No se encontró codificador hardware H.264 MFT (NVENC/QuickSync)"));
            }

            let activates = std::slice::from_raw_parts(activates_ptr, count as usize);
            let activate = activates[0].as_ref().ok_or_else(|| anyhow!("MFT vacío"))?;
            let mft: IMFTransform = activate.ActivateObject()?;

            // Los codificadores hardware (NVENC / QuickSync) son MFT asíncronos: desbloquear antes de configurar tipos
            let mut is_async = false;
            if let Ok(attrs) = mft.GetAttributes() {
                if attrs.GetUINT32(&MF_TRANSFORM_ASYNC).unwrap_or(0) != 0 {
                    attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
                    is_async = true;
                }
                let _ = attrs.SetUINT32(&MF_LOW_LATENCY, 1);
            }

            // Compartir dispositivo D3D11 con el MFT para evitar copias VRAM -> RAM -> VRAM
            let _ = mft.ProcessMessage(
                windows::Win32::Media::MediaFoundation::MFT_MESSAGE_SET_D3D_MANAGER,
                dxgi_mgr.as_raw() as usize,
            );

            let out_mt = MFCreateMediaType()?;
            out_mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            out_mt.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
            out_mt.SetUINT32(&MF_MT_AVG_BITRATE, bitrate_bps)?;
            out_mt.SetUINT64(&MF_MT_FRAME_SIZE, ((width as u64) << 32) | (height as u64))?;
            out_mt.SetUINT64(&MF_MT_FRAME_RATE, ((fps as u64) << 32) | 1)?;
            out_mt.SetUINT32(&MF_MT_INTERLACE_MODE, 2)?;
            mft.SetOutputType(0, &out_mt, 0)?;

            let in_mt = MFCreateMediaType()?;
            in_mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            in_mt.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
            in_mt.SetUINT64(&MF_MT_FRAME_SIZE, ((width as u64) << 32) | (height as u64))?;
            in_mt.SetUINT64(&MF_MT_FRAME_RATE, ((fps as u64) << 32) | 1)?;
            in_mt.SetUINT32(&MF_MT_INTERLACE_MODE, 2)?;
            mft.SetInputType(0, &in_mt, 0)?;

            let out_info = mft.GetOutputStreamInfo(0)?;
            let mft_provides_samples =
                (out_info.dwFlags & (MFT_STREAM_PROVIDES_SAMPLES | MFT_STREAM_CAN_PROVIDE_SAMPLES)) != 0;
            let out_buf_size = out_info.cbSize.max(256 * 1024);

            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;

            let event_gen = if is_async {
                Some(mft.cast::<IMFMediaEventGenerator>()?)
            } else {
                None
            };

            let nv12_desc = D3D11_TEXTURE2D_DESC {
                Width: width,
                Height: height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_NV12,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut nv12_tex_opt = None;
            device.CreateTexture2D(&nv12_desc, None, Some(&mut nv12_tex_opt))?;
            let nv12_tex = nv12_tex_opt.unwrap();

            // Procesador de video D3D11 por hardware (convierte BGRA -> NV12 sin usar CUDA shaders)
            let video_device: ID3D11VideoDevice = device.cast()?;
            let video_context: ID3D11VideoContext = context.cast()?;
            let content_desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: DXGI_RATIONAL { Numerator: fps, Denominator: 1 },
                InputWidth: width,
                InputHeight: height,
                OutputFrameRate: DXGI_RATIONAL { Numerator: fps, Denominator: 1 },
                OutputWidth: width,
                OutputHeight: height,
                Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
            };
            let enumerator = video_device.CreateVideoProcessorEnumerator(&content_desc)?;
            let processor = video_device.CreateVideoProcessor(&enumerator, 0)?;

            let out_view_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
                },
            };
            let nv12_res: ID3D11Resource = nv12_tex.cast()?;
            let mut output_view: Option<ID3D11VideoProcessorOutputView> = None;
            video_device.CreateVideoProcessorOutputView(
                &nv12_res,
                &enumerator,
                &out_view_desc,
                Some(&mut output_view),
            )?;
            let output_view = output_view.ok_or_else(|| anyhow!("OutputView vacío"))?;

            Ok(Self {
                mft,
                event_gen,
                mft_provides_samples,
                out_buf_size,
                pending_need_input: 0,
                pending_have_output: 0,
                _dxgi_mgr: dxgi_mgr,
                video_device,
                video_context,
                enumerator,
                processor,
                output_view,
                nv12_tex,
                start_instant: std::time::Instant::now(),
            })
        }
    }

    /// Convierte BGRA->NV12 en hardware y codifica H.264 Annex-B listo para enviar.
    pub fn encode_bgra_texture(
        &mut self,
        bgra_tex: &ID3D11Texture2D,
    ) -> Result<Option<(bool, Vec<u8>)>> {
        unsafe {
            let bgra_res: ID3D11Resource = bgra_tex.cast()?;
            let in_view_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                FourCC: 0,
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: 0 },
                },
            };
            let mut input_view: Option<ID3D11VideoProcessorInputView> = None;
            self.video_device.CreateVideoProcessorInputView(
                &bgra_res,
                &self.enumerator,
                &in_view_desc,
                Some(&mut input_view),
            )?;
            let input_view = input_view.ok_or_else(|| anyhow!("InputView vacío"))?;

            let mut streams = [D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                OutputIndex: 0,
                InputFrameOrField: 0,
                PastFrames: 0,
                FutureFrames: 0,
                pInputSurface: ManuallyDrop::new(Some(input_view)),
                ..Default::default()
            }];
            let blt_res = self
                .video_context
                .VideoProcessorBlt(&self.processor, &self.output_view, 0, &streams);
            ManuallyDrop::drop(&mut streams[0].pInputSurface);
            blt_res?;

            let buffer: IMFMediaBuffer = MFCreateDXGISurfaceBuffer(
                &ID3D11Texture2D::IID,
                &self.nv12_tex,
                0,
                false,
            )?;

            let sample: IMFSample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            let pts = (self.start_instant.elapsed().as_nanos() / 100) as i64;
            sample.SetSampleTime(pts)?;
            sample.SetSampleDuration(166_667)?;

            if self.event_gen.is_some() {
                self.drain_events(false)?;
                while self.pending_need_input == 0 {
                    if !self.wait_one_event(Duration::from_millis(2000))? {
                        return Err(anyhow!("El codificador no respondió (timeout esperando entrada)"));
                    }
                }
                self.mft.ProcessInput(0, &sample, 0)?;
                self.pending_need_input -= 1;

                self.drain_events(false)?;
                while self.pending_have_output == 0 && self.pending_need_input == 0 {
                    if !self.wait_one_event(Duration::from_millis(2000))? {
                        return Err(anyhow!("El codificador no respondió (timeout esperando salida)"));
                    }
                }
                if self.pending_have_output > 0 {
                    self.pending_have_output -= 1;
                    return self.pull_output();
                }
                Ok(None)
            } else {
                self.mft.ProcessInput(0, &sample, 0)?;
                self.pull_output()
            }
        }
    }

    /// Espera un evento del MFT con límite de tiempo (nunca bloquea para siempre).
    /// Devuelve true si llegó algún evento nuevo, false si venció el plazo.
    unsafe fn wait_one_event(&mut self, timeout: Duration) -> Result<bool> {
        let deadline = Instant::now() + timeout;
        loop {
            let before = self.pending_need_input + self.pending_have_output;
            self.drain_events(false)?;
            if self.pending_need_input + self.pending_have_output != before {
                return Ok(true);
            }
            if Instant::now() >= deadline {
                return Ok(false);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    unsafe fn drain_events(&mut self, wait_one: bool) -> Result<()> {
        let Some(ref gen) = self.event_gen else {
            return Ok(());
        };
        let flags = if wait_one {
            MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0)
        } else {
            MF_EVENT_FLAG_NO_WAIT
        };
        loop {
            match gen.GetEvent(flags) {
                Ok(ev) => {
                    let ev_type = ev.GetType()?;
                    if ev_type == ME_TRANSFORM_NEED_INPUT {
                        self.pending_need_input += 1;
                    } else if ev_type == ME_TRANSFORM_HAVE_OUTPUT {
                        self.pending_have_output += 1;
                    }
                    if wait_one {
                        return Ok(());
                    }
                }
                Err(e) if e.code() == MF_E_NO_EVENTS => return Ok(()),
                Err(e) => return Err(e.into()),
            }
        }
    }

    unsafe fn pull_output(&self) -> Result<Option<(bool, Vec<u8>)>> {
        let out_sample = if self.mft_provides_samples {
            None
        } else {
            let s: IMFSample = MFCreateSample()?;
            let b: IMFMediaBuffer = MFCreateMemoryBuffer(self.out_buf_size)?;
            s.AddBuffer(&b)?;
            Some(s)
        };
        let mut out_buf = [MFT_OUTPUT_DATA_BUFFER {
            dwStreamID: 0,
            pSample: ManuallyDrop::new(out_sample),
            dwStatus: 0,
            pEvents: ManuallyDrop::new(None),
        }];
        let mut status = 0u32;

        let res = self.mft.ProcessOutput(0, &mut out_buf, &mut status);
        let result = match res {
            Ok(()) => {
                if let Some(s) = out_buf[0].pSample.as_ref() {
                    let buf = s.ConvertToContiguousBuffer()?;
                    let mut ptr = std::ptr::null_mut();
                    let mut len = 0u32;
                    buf.Lock(&mut ptr, None, Some(&mut len))?;
                    let slice = std::slice::from_raw_parts(ptr, len as usize).to_vec();
                    buf.Unlock()?;
                    let is_keyframe = contains_idr_or_sps(&slice);
                    Ok(Some((is_keyframe, slice)))
                } else {
                    Ok(None)
                }
            }
            Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => Ok(None),
            Err(e) => Err(e.into()),
        };

        ManuallyDrop::drop(&mut out_buf[0].pSample);
        ManuallyDrop::drop(&mut out_buf[0].pEvents);
        result
    }
}

fn contains_idr_or_sps(annex_b: &[u8]) -> bool {
    annex_b.windows(5).any(|w| {
        (w[0..4] == [0, 0, 0, 1] && ((w[4] & 0x1F) == 5 || (w[4] & 0x1F) == 7))
            || (w[0..3] == [0, 0, 1] && ((w[3] & 0x1F) == 5 || (w[3] & 0x1F) == 7))
    })
}
