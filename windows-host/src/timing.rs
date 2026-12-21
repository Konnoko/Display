//! Esperas precisas en Windows.
//! `thread::sleep` depende de la resolución del temporizador del sistema (hasta ~15,6 ms) y Windows 11
//! puede ignorar timeBeginPeriod en procesos minimizados a la bandeja. Un temporizador de alta resolución
//! (CREATE_WAITABLE_TIMER_HIGH_RESOLUTION) mantiene los ~60 FPS aunque la ventana esté oculta.

use std::cell::Cell;
use std::ffi::c_void;
use std::time::Duration;

#[link(name = "kernel32")]
extern "system" {
    fn CreateWaitableTimerExW(
        attrs: *const c_void,
        name: *const u16,
        flags: u32,
        access: u32,
    ) -> *mut c_void;
    fn SetWaitableTimer(
        timer: *mut c_void,
        due_time: *const i64,
        period: i32,
        completion: *const c_void,
        arg: *const c_void,
        resume: i32,
    ) -> i32;
    fn WaitForSingleObject(handle: *mut c_void, ms: u32) -> u32;
}

#[link(name = "winmm")]
extern "system" {
    fn timeBeginPeriod(period: u32) -> u32;
}

const CREATE_WAITABLE_TIMER_HIGH_RESOLUTION: u32 = 0x0000_0002;
const TIMER_ALL_ACCESS: u32 = 0x001F_0003;

thread_local! {
    static TIMER: Cell<*mut c_void> = const { Cell::new(std::ptr::null_mut()) };
}

/// Pide resolución de 1 ms para todo el proceso (se llama una vez al inicio).
pub fn init() {
    unsafe {
        let _ = timeBeginPeriod(1);
    }
}

/// Duerme con precisión de ~1 ms. Si el temporizador de alta resolución no existe, usa thread::sleep.
pub fn precise_sleep(dur: Duration) {
    if dur.is_zero() {
        return;
    }
    let handle = TIMER.with(|t| {
        if t.get().is_null() {
            let h = unsafe {
                CreateWaitableTimerExW(
                    std::ptr::null(),
                    std::ptr::null(),
                    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                    TIMER_ALL_ACCESS,
                )
            };
            t.set(h);
        }
        t.get()
    });
    if handle.is_null() {
        std::thread::sleep(dur);
        return;
    }
    // Tiempo relativo en unidades de 100 ns (valor negativo)
    let due: i64 = -((dur.as_nanos() / 100) as i64).max(1);
    unsafe {
        if SetWaitableTimer(handle, &due, 0, std::ptr::null(), std::ptr::null(), 0) != 0 {
            WaitForSingleObject(handle, 100);
        } else {
            std::thread::sleep(dur);
        }
    }
}
