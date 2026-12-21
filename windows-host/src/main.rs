#![windows_subsystem = "windows"]

mod capture;
mod dpi;
mod encoder;
mod touch;
mod timing;
mod tray_ui;
mod vdd;
mod virtual_nav;

use anyhow::Result;
use capture::{CaptureOutcome, DxgiMonitorCapturer};
use encoder::HardwareH264Encoder;
use kokodisplay_protocol::{Packet, VirtualNavAction, DEFAULT_PORT, DISCOVERY_PORT};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::io::{BufWriter, Write};
use std::sync::{
    atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering},
    mpsc, Arc, RwLock,
};
use std::thread;
use std::time::{Duration, Instant};
use touch::VirtualTouchInjector;
use vdd::VirtualMonitor;
use virtual_nav::VirtualNavController;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Máximo de frames ya codificados esperando salir por la red. Si se alcanza, no se codifican más
/// hasta que la cola baje (así la latencia no crece y el flujo H.264 nunca pierde referencias).
const MAX_PENDING_FRAMES: usize = 3;

/// Mantiene el hilo de keepalive del VDD y lo detiene (esperando su fin) antes de soltar el monitor.
struct KeepaliveGuard {
    stop: Arc<AtomicBool>,
    join: Option<thread::JoinHandle<()>>,
}

impl KeepaliveGuard {
    fn start(vmon: &VirtualMonitor) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let join = vmon.spawn_keepalive(stop.clone());
        Self { stop, join }
    }
}

impl Drop for KeepaliveGuard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

/// Cierra el socket y marca la sesión como terminada aunque handle_client salga por un error (`?`).
struct SessionGuard {
    running: Arc<AtomicBool>,
    stream: TcpStream,
}

impl Drop for SessionGuard {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Relaxed);
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }
}

fn main() -> Result<()> {
    timing::init();
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let start_hidden = std::env::args().any(|a| a == "--tray");
    // 60 FPS is the default target frame rate
    let target_fps = Arc::new(AtomicU8::new(60));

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

    thread::spawn(|| {
        try_adb_reverse(false);
    });

    thread::spawn(|| {
        run_udp_discovery_server();
    });

    let fps_server = target_fps.clone();
    thread::spawn(move || {
        let addr = format!("0.0.0.0:{}", DEFAULT_PORT);
        let listener = match TcpListener::bind(&addr) {
            Ok(l) => l,
            Err(e) => {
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
                    tray_ui::push_log("Virtual display disconnected. Waiting for receiver...");
                }
                Err(e) => tray_ui::push_log(&format!("Connection error: {}", e)),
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
        "Receiver connected from {} ({}x{} @ {}Hz)",
        peer, width, height, refresh_hz
    ));

    let vmon = VirtualMonitor::attach_or_find(width, height, refresh_hz.min(60))?;
    let mut active_device_name = vmon.device_name.clone();
    // Hilo propio: el monitor virtual sigue vivo aunque la captura, el encoder o la red se atasquen
    let _keepalive = KeepaliveGuard::start(&vmon);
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
    let nav_ctrl = Arc::new(RwLock::new(VirtualNavController::new(&active_device_name)));
    let mut capturer = Some(DxgiMonitorCapturer::new(&active_device_name)?);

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

    let running = Arc::new(AtomicBool::new(true));
    let running_rx = running.clone();
    let injector_rx = injector.clone();
    let nav_rx = nav_ctrl.clone();
    let fps_rx = target_fps.clone();
    let mut reader = stream.try_clone()?;
    let device_name_rx = active_device_name.clone();

    // Hilo de envío: la red lenta ya no bloquea la captura ni el encoder
    let pending = Arc::new(AtomicUsize::new(0));
    let (tx, rx) = mpsc::channel::<Packet>();
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    // Buffer de envío del sistema pequeño: si la red se atrasa, la cola real se nota en `pending`
    // y no se esconde en cientos de KB dentro del SO (menos latencia acumulada en Wi-Fi).
    let _ = socket2::SockRef::from(&stream).set_send_buffer_size(64 * 1024);
    let mut writer = BufWriter::with_capacity(256 * 1024, stream.try_clone()?);
    let running_tx = running.clone();
    let pending_tx = pending.clone();
    let tx_thread = thread::spawn(move || {
        while let Ok(pkt) = rx.recv() {
            let res = pkt.write_to(&mut writer).and_then(|_| writer.flush());
            pending_tx.fetch_sub(1, Ordering::Relaxed);
            if res.is_err() {
                running_tx.store(false, Ordering::Relaxed);
                break;
            }
        }
    });
    let _session = SessionGuard {
        running: running.clone(),
        stream: stream.try_clone()?,
    };
    let mut needs_resend = false;
    let mut frames_sent: u64 = 0;
    let mut bytes_sent: u64 = 0;
    let mut last_stat = Instant::now();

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
                    if let Ok(mut nav) = nav_rx.write() {
                        nav.record_touch(x_norm, y_norm);
                    }
                }
                Ok(Packet::VirtualNav { action }) => {
                    let dispatched = nav_rx
                        .read()
                        .map(|nav| nav.dispatch(action))
                        .unwrap_or(false);
                    let label = match action {
                        VirtualNavAction::Back => "Back",
                        VirtualNavAction::Reload => "Reload",
                        VirtualNavAction::PlayPause => "Play/Pause",
                    };
                    if dispatched {
                        tray_ui::push_log(&format!(
                            "Virtual display nav: {} (primary focus untouched).",
                            label
                        ));
                    } else {
                        tray_ui::push_log(&format!(
                            "Virtual display nav: {} (no target window on virtual monitor).",
                            label
                        ));
                    }
                }
                Ok(Packet::SetDpiScale { scale_percent }) => {
                    if let Ok(rep) = dpi::set_monitor_dpi_percent(&device_name_rx, scale_percent) {
                        if let Ok(mut inj) = injector_rx.write() {
                            inj.refresh_rect(&device_name_rx);
                        }
                        if let Ok(mut nav) = nav_rx.write() {
                            nav.refresh_rect(&device_name_rx);
                        }
                        tray_ui::push_log(&format!("Virtual DPI adjusted to {}%", rep.applied));
                    }
                }
                Ok(Packet::SetTargetFps { fps }) => {
                    let clamped = fps.clamp(15, 60);
                    fps_rx.store(clamped, Ordering::Relaxed);
                    tray_ui::notify_fps_changed();
                    tray_ui::push_log(&format!("VFR cap updated to {} FPS from receiver.", clamped));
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

    let start = Instant::now();
    let mut last_sent = Instant::now() - Duration::from_millis(40);
    let mut last_keepalive = Instant::now() - Duration::from_millis(200);

    while running.load(Ordering::Relaxed) {
        let cur_fps = target_fps.load(Ordering::Relaxed).clamp(15, 60) as u64;
        let min_frame_interval = Duration::from_micros(1_000_000 / cur_fps);
        let since_last = last_sent.elapsed();
        if since_last < min_frame_interval {
            // Espera exacta hasta el siguiente frame (sin depender de la resolución del temporizador)
            timing::precise_sleep(min_frame_interval - since_last);
            continue;
        }

        let outcome = match capturer.as_mut() {
            Some(cap) => match cap.acquire_changed_texture(16) {
                Ok(o) => o,
                Err(e) => {
                    // Un fallo puntual de captura ya no termina la sesión: se intenta recuperar
                    tray_ui::push_log(&format!("Capture error ({:#}); recovering...", e));
                    CaptureOutcome::AccessLost
                }
            },
            None => CaptureOutcome::AccessLost,
        };

        // Si se saltaron frames por red lenta y la pantalla quedó quieta, reenviar el último estado
        let outcome = match outcome {
            CaptureOutcome::Timeout
                if needs_resend && pending.load(Ordering::Relaxed) < MAX_PENDING_FRAMES =>
            {
                match capturer.as_ref().map(|c| c.compose_latest()) {
                    Some(Ok(t)) => CaptureOutcome::Frame(t),
                    _ => CaptureOutcome::Timeout,
                }
            }
            other => other,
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
                    &nav_ctrl,
                    &running,
                    &mut last_keepalive,
                )? {
                    break;
                }
            }
            CaptureOutcome::Frame(tex) => {
                if pending.load(Ordering::Relaxed) >= MAX_PENDING_FRAMES {
                    // Red atrasada: este frame aún no se codificó, así que saltarlo no rompe el flujo H.264
                    needs_resend = true;
                    if let Some(cap) = capturer.as_ref() {
                        cap.release_frame();
                    }
                    timing::precise_sleep(Duration::from_millis(2));
                    continue;
                }
                let enc_res = match encoder.as_mut() {
                    Some(enc) => enc.encode_bgra_texture(&tex),
                    None => Err(anyhow::anyhow!("Encoder not initialized")),
                };
                if let Some(cap) = capturer.as_ref() {
                    cap.release_frame();
                }

                match enc_res {
                    Ok(Some((is_keyframe, payload))) => {
                        if frames_sent == 0 {
                            tray_ui::push_log(&format!(
                                "First frame encoded ({} bytes, keyframe={}).",
                                payload.len(),
                                is_keyframe
                            ));
                        }
                        frames_sent += 1;
                        bytes_sent += payload.len() as u64;
                        if last_stat.elapsed() >= Duration::from_secs(5) {
                            tray_ui::push_log(&format!(
                                "Stream: {} frames, {} KB in {:.0}s.",
                                frames_sent,
                                bytes_sent / 1024,
                                last_stat.elapsed().as_secs_f32()
                            ));
                            frames_sent = 1;
                            bytes_sent = 0;
                            last_stat = Instant::now();
                        }
                        let pkt = Packet::VideoFrame {
                            is_keyframe,
                            pts_ms: start.elapsed().as_millis() as u32,
                            payload,
                        };
                        pending.fetch_add(1, Ordering::Relaxed);
                        if tx.send(pkt).is_err() {
                            pending.fetch_sub(1, Ordering::Relaxed);
                            running.store(false, Ordering::Relaxed);
                        }
                        needs_resend = false;
                        last_sent = Instant::now();
                    }
                    Ok(None) => {}
                    Err(e) => {
                        tray_ui::push_log(&format!("Encoding error ({:#}); recovering...", e));
                        if !recover_capture_pipeline(
                            &mut active_device_name,
                            &vmon,
                            &mut capturer,
                            &mut encoder,
                            &injector,
                            &nav_ctrl,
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
    drop(tx);
    let _ = tx_thread.join();
    let _ = rx_thread.join();
    drop(encoder);
    drop(capturer);
    drop(_keepalive);
    drop(vmon);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn recover_capture_pipeline(
    device_name: &mut String,
    vmon: &VirtualMonitor,
    capturer: &mut Option<DxgiMonitorCapturer>,
    encoder: &mut Option<HardwareH264Encoder>,
    injector: &Arc<RwLock<VirtualTouchInjector>>,
    nav_ctrl: &Arc<RwLock<VirtualNavController>>,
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
                tray_ui::push_log(&format!(
                    "Virtual display moved from {} to {}",
                    device_name, found
                ));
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
                    if let Ok(mut nav) = nav_ctrl.write() {
                        nav.refresh_rect(device_name);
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
                if let Ok(mut nav) = nav_ctrl.write() {
                    nav.refresh_rect(device_name);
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
        tray_ui::push_log("adb.exe not found or device not connected over USB.");
    }
}
