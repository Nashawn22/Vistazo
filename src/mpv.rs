// Video and sound through libmpv, on a thread of its own.
use crate::view;
use crate::wide;
use std::ffi::{c_char, c_int, c_void, CString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;
use windows::core::*;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

type Handle = *mut c_void;
#[repr(C)]
struct Event {
    id: c_int,
    error: c_int,
    reply: u64,
    data: *mut c_int,
}
struct Api {
    create: unsafe extern "C" fn() -> Handle,
    initialize: unsafe extern "C" fn(Handle) -> c_int,
    destroy: unsafe extern "C" fn(Handle),
    wakeup: unsafe extern "C" fn(Handle),
    option: unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int,
    get: unsafe extern "C" fn(Handle, *const c_char, c_int, *mut c_void) -> c_int,
    command: unsafe extern "C" fn(Handle, u64, *const *const c_char) -> c_int,
    wait: unsafe extern "C" fn(Handle, f64) -> *mut Event,
}
fn file() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.with_file_name("libmpv-2.dll"))
}
pub fn available() -> bool {
    file().is_some_and(|f| f.exists())
}
fn api() -> Option<&'static Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(|| unsafe {
        let name = wide(&file()?.to_string_lossy());
        let library = LoadLibraryW(PCWSTR(name.as_ptr())).ok()?;
        macro_rules! get {
            ($symbol:literal) => {
                std::mem::transmute(GetProcAddress(library, PCSTR(concat!($symbol, "\0").as_ptr()))?)
            };
        }
        Some(Api { create: get!("mpv_create"), initialize: get!("mpv_initialize"), destroy: get!("mpv_terminate_destroy"), wakeup: get!("mpv_wakeup"), option: get!("mpv_set_option_string"), get: get!("mpv_get_property"), command: get!("mpv_command_async"), wait: get!("mpv_wait_event") })
    })
    .as_ref()
}

pub enum News {
    Size(f64, f64),
    Ready, // the first picture is decoded
    Failed,
    SeekDone,
    Status { at: f64, length: f64, paused: bool },
}
pub struct Player {
    handle: Arc<Mutex<usize>>,
    closed: Arc<AtomicBool>,
}
impl Player {
    // `window` shows the picture; 0 for sound alone. It is destroyed afterwards.
    pub fn start(path: &Path, window: isize, version: u64) -> Player {
        let player = Player { handle: Arc::new(Mutex::new(0)), closed: Arc::new(AtomicBool::new(false)) };
        let (handle, closed, path) = (player.handle.clone(), player.closed.clone(), path.to_owned());
        std::thread::spawn(move || unsafe {
            if run(&path, window, version, &handle, &closed).is_none() {
                view::deliver(version, News::Failed);
            }
            let old = std::mem::take(&mut *handle.lock().unwrap());
            closed.store(true, Relaxed);
            if old != 0 {
                if let Some(api) = api() {
                    (api.destroy)(old as Handle);
                }
            }
            view::destroy(window);
        });
        player
    }
    // Queued inside the player; never waits.
    pub fn send(&self, arguments: &[&str]) {
        let handle = self.handle.lock().unwrap();
        let Some(api) = api().filter(|_| *handle != 0) else { return };
        let texts: Vec<CString> = arguments.iter().filter_map(|a| CString::new(*a).ok()).collect();
        let mut pointers: Vec<*const c_char> = texts.iter().map(|t| t.as_ptr()).collect();
        pointers.push(std::ptr::null());
        unsafe {
            (api.command)(*handle as Handle, 0, pointers.as_ptr());
        }
    }
    pub fn set(&self, name: &str, value: &str) {
        self.send(&["set", name, value]);
    }
    pub fn seek(&self, seconds: f64, exact: bool) {
        self.send(&["seek", &format!("{seconds:.3}"), if exact { "absolute+exact" } else { "absolute+keyframes" }]);
    }
}
impl Drop for Player {
    fn drop(&mut self) {
        self.closed.store(true, Relaxed);
        let handle = self.handle.lock().unwrap();
        if *handle != 0 {
            if let Some(api) = api() {
                unsafe { (api.wakeup)(*handle as Handle) };
            }
        }
    }
}
unsafe fn run(path: &Path, window: isize, version: u64, handle: &Mutex<usize>, closed: &AtomicBool) -> Option<()> {
    let api = api()?;
    let mpv = (api.create)();
    if mpv.is_null() {
        return None;
    }
    let option = |name: &str, value: &str| {
        if let (Ok(n), Ok(v)) = (CString::new(name), CString::new(value)) {
            (api.option)(mpv, n.as_ptr(), v.as_ptr());
        }
    };
    if window != 0 {
        option("wid", &window.to_string());
        for (n, v) in [("vo", "gpu"), ("gpu-context", "d3d11"), ("hwdec", "d3d11va"), ("profile", "fast")] {
            option(n, v);
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            option("gpu-shader-cache-dir", &PathBuf::from(local).join("Vistazo").join("video-cache").to_string_lossy());
        }
    } else {
        option("vid", "no");
        option("vo", "null");
    }
    // Only plays the given file: no user config, scripts, downloads, or files
    // referenced from inside it.
    for name in ["config", "load-scripts", "osc", "ytdl", "input-default-bindings", "input-vo-keyboard", "input-cursor", "input-media-keys", "terminal", "access-references", "save-position-on-quit", "audio-display", "cache"] {
        option(name, "no");
    }
    // Speed changes are heard (and, as the picture follows the sound, seen) only after
    // the sound already prepared has played: keep little of it.
    for (n, v) in [("audio-buffer", "0.03"), ("af", "scaletempo2"), ("sub-auto", "no"), ("audio-file-auto", "no"), ("osd-level", "0"), ("keep-open", "yes"), ("pause", "yes")] {
        option(n, v);
    }
    if (api.initialize)(mpv) < 0 {
        (api.destroy)(mpv);
        return None;
    }
    *handle.lock().unwrap() = mpv as usize;
    let text = CString::new(path.to_string_lossy().as_ref()).ok()?;
    let load = CString::new("loadfile").ok()?;
    let arguments = [load.as_ptr(), text.as_ptr(), std::ptr::null()];
    (api.command)(mpv, 0, arguments.as_ptr());
    let names: Vec<CString> = ["dwidth", "dheight", "time-pos", "duration", "pause"].iter().map(|n| CString::new(*n).unwrap()).collect();
    let number = |i: usize| {
        let mut value = 0f64;
        if (api.get)(mpv, names[i].as_ptr(), 5, &mut value as *mut _ as _) >= 0 { value } else { 0.0 }
    };
    let mut ready = false;
    let mut polled = Instant::now();
    while !closed.load(Relaxed) {
        let event = &*(api.wait)(mpv, 0.1);
        match event.id {
            1 => break,
            17 if window != 0 => {
                let (w, h) = (number(0), number(1));
                if w > 0.0 && h > 0.0 {
                    view::deliver(version, News::Size(w, h));
                }
            }
            // Playback restart: the first picture, or a finished seek.
            21 => view::deliver(version, if std::mem::replace(&mut ready, true) { News::SeekDone } else { News::Ready }),
            7 if !event.data.is_null() && *event.data == 4 => view::deliver(version, News::Failed),
            _ => {}
        }
        if polled.elapsed().as_millis() < 100 {
            continue;
        }
        polled = Instant::now();
        let mut flag: c_int = 0;
        let paused = (api.get)(mpv, names[4].as_ptr(), 3, &mut flag as *mut _ as _) >= 0 && flag != 0;
        view::deliver(version, News::Status { at: number(2), length: number(3), paused });
    }
    Some(())
}
