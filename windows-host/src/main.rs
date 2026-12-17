#![windows_subsystem = "windows"]

mod capture;
mod dpi;
mod encoder;
mod touch;
mod tray_ui;
mod vdd;

use anyhow::Result;
use capture::{CaptureOutcome, DxgiMonitorCapturer};
use encoder::HardwareH264Encoder;
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::sync::{
    atomic::{AtomicBool, AtomicU8, Ordering},
    Arc, RwLock,
};
use std::thread;
use std::time::{Duration, Instant};
use kokodisplay_protocol::{Packet, DEFAULT_PORT, DISCOVERY_PORT};
use touch::VirtualTouchInjector;
use vdd::VirtualMonitor;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn main() -> Result<()> {
    // Crítico para que los rectángulos de los monitores coincidan cuando la tablet usa otro DPI
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let start_hidden = std::env::args().any(|a| a == "--tray");
    let target_fps = Arc::new(AtomicU8::new(45));

    tray_ui::init_shared_state(
        target_fps.clone(),
        Box::new(|| {
            thread::spawn(|| {
                try_adb_reverse(true);
            });
        }),
    );

    let local_ip = detect_local_ipv4().unwrap_or_else(|| "Not detected".to_string());
    tray_ui::set_network_info(&format!(
        "USB: 127.0.0.1:{}  |  Wi-Fi: {}:{}",
        DEFAULT_PORT, local_ip, DEFAULT_PORT
    ));
    tray_ui::push_log(&format!(
        "Host ready on port {} (Wi-Fi LAN: {})",
        DEFAULT_PORT, local_ip
    ));

    // Intentar abrir el túnel USB automáticamente al iniciar (sin mostrar consola)
    thread::spawn(|| {
        try_adb_reverse(false);
    });

    // Hilo de autodescubrimiento Wi-Fi en LAN (puerto UDP 29501)
    thread::spawn(|| {
        run_udp_discovery_server();
    });

    // Hilo principal de escucha TCP (0 MB VRAM en espera; la pantalla virtual solo se crea al conectar la Tab A9)
    let fps_server = target_fps.clone();
    thread::spawn(move || {
        let addr = format!("0.0.0.0:{}", DEFAULT_PORT);
        let listener = match TcpListener::bind(&addr) {
            Ok(l) => l,
            Err(e) => {
                tray_ui::set_status(&format!("Error: port {} is already in use", DEFAULT_PORT));
                tray_ui::push_log(&format!("Could not open port {}: {}", DEFAULT_PORT, e));
                return;
            }
        };

        for stream in listener.incoming() {
            match stream {
                Ok(client) => {
                    let _ = client.set_nodelay(true);
                    if let Err(e) = handle_client(client, &fps_server) {
                        tray_ui::push_log(&format!("Session ended: {:#}", e));
                    }
                    tray_ui::set_status("Standby — Virtual display off (0 MB VRAM)");
                    tray_ui::push_log("Virtual display off. Waiting for tablet connection...");
                }
                Err(e) => tray_ui::push_log(&format!("Error accepting connection: {}", e)),
            }
        }
    });

    tray_ui::run_window_and_tray(start_hidden)
}

fn handle_client(mut stream: TcpStream, target_fps: &Arc<AtomicU8>) -> Result<()> {
    let peer = stream
        .peer_addr()
        .map(|a| a.ip().to_string())
        .unwrap_or_else(|_| "unknown".to_string());

    // 1. Esperar Handshake de la Samsung Tab A9
    let (width, height, refresh_hz, initial_dpi) = match Packet::read_from(&mut stream)? {
        Packet::Handshake {
            width,
            height,
            refresh_hz,
            dpi_percent,
        } => (width as u32, height as u32, refresh_hz as u32, dpi_percent),
        other => anyhow::bail!("Expected Handshake packet, received {:?}", other),
    };

    tray_ui::push_log(&format!(
        "Tablet connected from {} ({}x{} @ {}Hz)",
        peer, width, height, refresh_hz
    ));
    tray_ui::set_status("Starting virtual secondary display...");

    // 2. Crear monitor virtual bajo demanda y aplicar escala DPI por defecto
    let vmon = VirtualMonitor::attach_or_find(width, height, refresh_hz.min(60))?;
    let mut active_device_name = vmon.device_name.clone();
    thread::sleep(Duration::from_millis(150));
    vmon.ping_keepalive();
    match dpi::set_monitor_dpi_percent(&active_device_name, initial_dpi) {
        Ok(rep) => tray_ui::push_log(&format!(
            "Virtual display DPI set to {}% (Windows range: {}%–{}%)",
            rep.applied, rep.min_allowed, rep.max_allowed
        )),
        Err(e) => tray_ui::push_log(&format!("Initial DPI warning: {:#}", e)),
    }
    thread::sleep(Duration::from_millis(300));
    vmon.ping_keepalive();

    let injector = Arc::new(RwLock::new(VirtualTouchInjector::new(&active_device_name)?));
    let mut capturer = Some(DxgiMonitorCapturer::new(&active_device_name)?);
    // Configuramos el MFT hardware hasta 60 FPS para cambiar dinámicamente entre 30 / 45 / 60 FPS sin reiniciar NVENC
    let mut encoder = {
        let cap = capturer.as_ref().unwrap();
        Some(HardwareH264Encoder::new(
            &cap.device,
            &cap.context,
            cap.width,
            cap.height,
            60,
            6_500_000,
        )?)
    };

    if let Some(cap) = capturer.as_ref() {
        let cur_fps = target_fps.load(Ordering::Relaxed);
        tray_ui::set_status(&format!(
            "Connected ({}) — {}x{} · {} FPS",
            if peer == "127.0.0.1" { "USB" } else { "Wi-Fi" },
            cap.width,
            cap.height,
            cur_fps
        ));
    }

    let running = Arc::new(AtomicBool::new(true));
    let running_rx = running.clone();
    let injector_rx = injector.clone();
    let fps_rx = target_fps.clone();
    let mut reader = stream.try_clone()?;
    let device_name_rx = active_device_name.clone();
    let stream_w = capturer.as_ref().map(|c| c.width).unwrap_or(1280);
    let stream_h = capturer.as_ref().map(|c| c.height).unwrap_or(800);
    let transport_label = if peer == "127.0.0.1" { "USB" } else { "Wi-Fi" };

    // Hilo receptor de comandos (táctil, FPS dinámico, ping)
    let rx_thread = thread::spawn(move || {
        while running_rx.load(Ordering::Relaxed) {
            match Packet::read_from(&mut reader) {
                Ok(Packet::Touch {
                    pointer_id,
                    action,
                    x_norm,
                    y_norm,
                }) => {
                    if let Ok(inj) = injector_rx.read() {
                        inj.inject(pointer_id, action, x_norm, y_norm);
                    }
                }
                Ok(Packet::SetDpiScale { scale_percent }) => {
                    if let Ok(rep) = dpi::set_monitor_dpi_percent(&device_name_rx, scale_percent) {
                        if let Ok(mut inj) = injector_rx.write() {
                            inj.refresh_rect(&device_name_rx);
                        }
                        tray_ui::push_log(&format!("Virtual DPI adjusted to {}%", rep.applied));
                    }
                }
                Ok(Packet::SetTargetFps { fps }) => {
                    let clamped = fps.clamp(15, 60);
                    fps_rx.store(clamped, Ordering::Relaxed);
                    tray_ui::notify_fps_changed();
                    tray_ui::set_status(&format!(
                        "Connected ({}) — {}x{} · {} FPS",
                        transport_label, stream_w, stream_h, clamped
                    ));
                    tray_ui::push_log(&format!("VFR cap updated to {} FPS from tablet.", clamped));
                }
                Ok(Packet::Ping(_)) => {}
                Ok(_) => {}
                Err(_) => {
                    running_rx.store(false, Ordering::Relaxed);
                    break;
                }
            }
        }
    });

    // Bucle de captura VFR dinámico (30 / 45 / 60 FPS según el selector)
    let start = Instant::now();
    let mut last_sent = Instant::now() - Duration::from_millis(40);
    let mut last_keepalive = Instant::now() - Duration::from_millis(200);

    while running.load(Ordering::Relaxed) {
        if last_keepalive.elapsed() >= Duration::from_millis(100) {
            vmon.ping_keepalive();
            last_keepalive = Instant::now();
        }

        let cur_fps = target_fps.load(Ordering::Relaxed).clamp(15, 60) as u64;
        let min_frame_interval = Duration::from_millis((1000 / cur_fps).max(16));
        if last_sent.elapsed() < min_frame_interval {
            thread::sleep(Duration::from_millis(3));
            continue;
        }

        let outcome = match capturer.as_mut() {
            Some(cap) => cap.acquire_changed_texture(16)?,
            None => CaptureOutcome::AccessLost,
        };

        match outcome {
            CaptureOutcome::Timeout => {}
            CaptureOutcome::AccessLost => {
                if !recover_capture_pipeline(
                    &mut active_device_name,
                    &vmon,
                    &mut capturer,
                    &mut encoder,
                    &injector,
                    &running,
                    &mut last_keepalive,
                )? {
                    break;
                }
            }
            CaptureOutcome::Frame(tex) => {
                let enc_res = match encoder.as_mut() {
                    Some(enc) => enc.encode_bgra_texture(&tex),
                    None => Err(anyhow::anyhow!("Encoder not initialized")),
                };
                if let Some(cap) = capturer.as_ref() {
                    cap.release_frame();
                }
                match enc_res {
                    Ok(Some((is_keyframe, payload))) => {
                        let pkt = Packet::VideoFrame {
                            is_keyframe,
                            pts_ms: start.elapsed().as_millis() as u32,
                            payload,
                        };
                        if pkt.write_to(&mut stream).is_err() {
                            running.store(false, Ordering::Relaxed);
                        }
                        last_sent = Instant::now();
                    }
                    Ok(None) => {}
                    Err(e) => {
                        tray_ui::push_log(&format!(
                            "Encoding error ({:#}); recovering...",
                            e
                        ));
                        if !recover_capture_pipeline(
                            &mut active_device_name,
                            &vmon,
                            &mut capturer,
                            &mut encoder,
                            &injector,
                            &running,
                            &mut last_keepalive,
                        )? {
                            break;
                        }
                    }
                }
            }
        }
    }

    let _ = stream.shutdown(std::net::Shutdown::Both);
    let _ = rx_thread.join();
    drop(encoder);
    drop(capturer);
    drop(vmon);
    Ok(())
}

fn recover_capture_pipeline(
    device_name: &mut String,
    vmon: &VirtualMonitor,
    capturer: &mut Option<DxgiMonitorCapturer>,
    encoder: &mut Option<HardwareH264Encoder>,
    injector: &Arc<RwLock<VirtualTouchInjector>>,
    running: &Arc<AtomicBool>,
    last_keepalive: &mut Instant,
) -> Result<bool> {
    tray_ui::push_log("Recovering DXGI capture after mode or overlay change...");
    let mut last_err = String::new();

    for attempt in 1..=25 {
        if !running.load(Ordering::Relaxed) {
            return Ok(false);
        }
        if last_keepalive.elapsed() >= Duration::from_millis(100) {
            vmon.ping_keepalive();
            *last_keepalive = Instant::now();
        }
        thread::sleep(Duration::from_millis(180));

        if let Some(found) = vdd::find_virtual_display_device_name() {
            if !found.eq_ignore_ascii_case(device_name) {
                tray_ui::push_log(&format!("Virtual display moved from {} to {}", device_name, found));
                *device_name = found;
            }
        }

        if attempt == 6 {
            if let Ok(Some(rep)) = dpi::clamp_if_above_max(device_name) {
                tray_ui::push_log(&format!(
                    "DPI adjusted to {}% to recover DXGI.",
                    rep.applied
                ));
                thread::sleep(Duration::from_millis(250));
            }
        }

        if let Some(cap) = capturer.as_mut() {
            match cap.recreate_duplication(device_name) {
                Ok(dims_changed) => {
                    if dims_changed || encoder.is_none() {
                        *encoder = None;
                        *encoder = Some(HardwareH264Encoder::new(
                            &cap.device,
                            &cap.context,
                            cap.width,
                            cap.height,
                            60,
                            6_500_000,
                        )?);
                    }
                    if let Ok(mut inj) = injector.write() {
                        inj.refresh_rect(device_name);
                    }
                    tray_ui::push_log(&format!(
                        "DXGI capture recovered ({}x{}, attempt {})",
                        cap.width, cap.height, attempt
                    ));
                    return Ok(true);
                }
                Err(e) => {
                    let msg = format!("{:#}", e);
                    if msg != last_err {
                        last_err = msg;
                    }
                }
            }
        }

        *encoder = None;
        *capturer = None;
        match DxgiMonitorCapturer::new(device_name) {
            Ok(new_cap) => {
                let new_enc = HardwareH264Encoder::new(
                    &new_cap.device,
                    &new_cap.context,
                    new_cap.width,
                    new_cap.height,
                    60,
                    6_500_000,
                )?;
                let w = new_cap.width;
                let h = new_cap.height;
                *capturer = Some(new_cap);
                *encoder = Some(new_enc);
                if let Ok(mut inj) = injector.write() {
                    inj.refresh_rect(device_name);
                }
                tray_ui::push_log(&format!(
                    "D3D11/NVENC pipeline rebuilt ({}x{}, attempt {})",
                    w, h, attempt
                ));
                return Ok(true);
            }
            Err(e) => {
                let msg = format!("{:#}", e);
                if msg != last_err {
                    last_err = msg;
                }
            }
        }
    }
    Err(anyhow::anyhow!(
        "Could not recover DXGI capture after 25 attempts ({})",
        last_err
    ))
}

fn run_udp_discovery_server() {
    let Ok(sock) = UdpSocket::bind(format!("0.0.0.0:{}", DISCOVERY_PORT)) else {
        return;
    };
    let host_name = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC-Windows".to_string());
    let mut buf = [0u8; 128];
    loop {
        if let Ok((len, src)) = sock.recv_from(&mut buf) {
            if &buf[..len] == b"KOKODISPLAY_DISCOVER" || &buf[..len] == b"TABDISPLAY_DISCOVER" {
                let reply = format!("KOKODISPLAY_HOST|{}", host_name);
                let _ = sock.send_to(reply.as_bytes(), src);
            }
        }
    }
}

fn detect_local_ipv4() -> Option<String> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("8.8.8.8:80").ok()?;
    Some(sock.local_addr().ok()?.ip().to_string())
}

fn try_adb_reverse(verbose: bool) {
    let mut candidates = vec!["adb".to_string()];
    if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
        candidates.push(format!("{}\\Android\\Sdk\\platform-tools\\adb.exe", local_app));
    }

    for exe in candidates {
        let res = Command::new(&exe)
            .args([
                "reverse",
                &format!("tcp:{}", DEFAULT_PORT),
                &format!("tcp:{}", DEFAULT_PORT),
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
        if let Ok(out) = res {
            if out.status.success() {
                tray_ui::push_log(&format!("USB tunnel (adb reverse tcp:{}) active.", DEFAULT_PORT));
                return;
            } else if verbose {
                let err = String::from_utf8_lossy(&out.stderr);
                tray_ui::push_log(&format!("ADB USB: {}", err.trim()));
                return;
            }
        }
    }
    if verbose {
        tray_ui::push_log("adb.exe not found or tablet not connected over USB.");
    }
}
