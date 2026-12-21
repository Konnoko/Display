use jni::objects::{GlobalRef, JClass, JObject, JString, JValue};
use jni::sys::{jfloat, jint};
use jni::{JNIEnv, JavaVM};
use kokodisplay_protocol::{Packet, TouchAction, VirtualNavAction};
use std::io::Write;
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::Duration;

static STREAM_TX: OnceLock<Mutex<Option<TcpStream>>> = OnceLock::new();
static ACTIVE_SESSION: AtomicU64 = AtomicU64::new(0);

fn tx_slot() -> &'static Mutex<Option<TcpStream>> {
    STREAM_TX.get_or_init(|| Mutex::new(None))
}

fn close_active_socket() {
    if let Ok(mut guard) = tx_slot().lock() {
        if let Some(stream) = guard.take() {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

fn notify_state(jvm: &JavaVM, cb_ref: &GlobalRef, connected: bool, message: &str) {
    if let Ok(mut jenv) = jvm.attach_current_thread() {
        if let Ok(jmsg) = jenv.new_string(message) {
            let jmsg_obj: JObject = jmsg.into();
            let _ = jenv.call_method(
                cb_ref.as_obj(),
                "onConnectionState",
                "(ZLjava/lang/String;)V",
                &[JValue::Bool(u8::from(connected)), JValue::Object(&jmsg_obj)],
            );
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_com_kokodisplay_app_RustBridge_disconnect(
    _env: JNIEnv,
    _class: JClass,
) {
    ACTIVE_SESSION.fetch_add(1, Ordering::SeqCst);
    close_active_socket();
}

#[no_mangle]
pub extern "system" fn Java_com_kokodisplay_app_RustBridge_connect(
    mut env: JNIEnv,
    _class: JClass,
    host: JString,
    port: jint,
    width: jint,
    height: jint,
    dpi_percent: jint,
    target_fps: jint,
    callback: JObject,
) {
    let host_str: String = match env.get_string(&host) {
        Ok(s) => s.into(),
        Err(_) => return,
    };
    let jvm: JavaVM = match env.get_java_vm() {
        Ok(vm) => vm,
        Err(_) => return,
    };
    let cb_ref: GlobalRef = match env.new_global_ref(callback) {
        Ok(r) => r,
        Err(_) => return,
    };

    let session_id = ACTIVE_SESSION.fetch_add(1, Ordering::SeqCst) + 1;
    close_active_socket();

    thread::spawn(move || {
        let addr_str = format!("{}:{}", host_str, port);
        let sock_addr = match addr_str.to_socket_addrs().ok().and_then(|mut it| it.next()) {
            Some(a) => a,
            None => {
                notify_state(&jvm, &cb_ref, false, "Invalid IP address");
                return;
            }
        };

        let mut stream = match TcpStream::connect_timeout(&sock_addr, Duration::from_secs(4)) {
            Ok(s) => {
                let _ = s.set_nodelay(true);
                s
            }
            Err(_) => {
                if ACTIVE_SESSION.load(Ordering::SeqCst) == session_id {
                    notify_state(
                        &jvm,
                        &cb_ref,
                        false,
                        "Host PC not found — tap refresh to retry",
                    );
                }
                return;
            }
        };

        if ACTIVE_SESSION.load(Ordering::SeqCst) != session_id {
            let _ = stream.shutdown(Shutdown::Both);
            return;
        }

        let handshake = Packet::Handshake {
            width: width as u16,
            height: height as u16,
            refresh_hz: 60,
            dpi_percent: dpi_percent as u16,
        };
        if handshake.write_to(&mut stream).is_err() {
            notify_state(&jvm, &cb_ref, false, "Failed to start display session");
            return;
        }

        let fps_pkt = Packet::SetTargetFps {
            fps: (target_fps as u8).clamp(15, 60),
        };
        let _ = fps_pkt.write_to(&mut stream);
        let _ = stream.flush();

        if let Ok(writer) = stream.try_clone() {
            if let Ok(mut guard) = tx_slot().lock() {
                if ACTIVE_SESSION.load(Ordering::SeqCst) == session_id {
                    *guard = Some(writer);
                }
            }
        }

        notify_state(&jvm, &cb_ref, true, "Connected");

        while let Ok(pkt) = Packet::read_from(&mut stream) {
            if ACTIVE_SESSION.load(Ordering::SeqCst) != session_id {
                break;
            }
            if let Packet::VideoFrame {
                pts_ms, payload, ..
            } = pkt
            {
                if let Ok(mut jenv) = jvm.attach_current_thread() {
                    if let Ok(jbytes) = jenv.byte_array_from_slice(&payload) {
                        let _ = jenv.call_method(
                            cb_ref.as_obj(),
                            "onVideoFrame",
                            "([BJ)V",
                            &[JValue::Object(&jbytes), JValue::Long(pts_ms as i64)],
                        );
                    }
                }
            }
        }

        if ACTIVE_SESSION.load(Ordering::SeqCst) == session_id {
            close_active_socket();
            notify_state(&jvm, &cb_ref, false, "Session disconnected");
        }
    });
}

#[no_mangle]
pub extern "system" fn Java_com_kokodisplay_app_RustBridge_sendTouch(
    _env: JNIEnv,
    _class: JClass,
    pointer_id: jint,
    action_code: jint,
    x_norm: jfloat,
    y_norm: jfloat,
) {
    let action = match action_code {
        0 => TouchAction::Down,
        1 => TouchAction::Move,
        2 => TouchAction::Up,
        _ => TouchAction::Cancel,
    };
    let pkt = Packet::Touch {
        pointer_id: pointer_id as u8,
        action,
        x_norm,
        y_norm,
    };
    if let Ok(mut guard) = tx_slot().lock() {
        if let Some(stream) = guard.as_mut() {
            let _ = pkt.write_to(stream);
            let _ = stream.flush();
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_com_kokodisplay_app_RustBridge_sendTargetFps(
    _env: JNIEnv,
    _class: JClass,
    fps: jint,
) {
    let pkt = Packet::SetTargetFps {
        fps: (fps as u8).clamp(15, 60),
    };
    if let Ok(mut guard) = tx_slot().lock() {
        if let Some(stream) = guard.as_mut() {
            let _ = pkt.write_to(stream);
            let _ = stream.flush();
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_com_kokodisplay_app_RustBridge_sendVirtualNav(
    _env: JNIEnv,
    _class: JClass,
    action_code: jint,
) {
    let action = match action_code {
        0 => VirtualNavAction::Back,
        1 => VirtualNavAction::Reload,
        2 => VirtualNavAction::PlayPause,
        _ => return,
    };
    let pkt = Packet::VirtualNav { action };
    if let Ok(mut guard) = tx_slot().lock() {
        if let Some(stream) = guard.as_mut() {
            let _ = pkt.write_to(stream);
            let _ = stream.flush();
        }
    }
}
