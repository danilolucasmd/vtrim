use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::ptr;

#[repr(C)]
struct RawHandle {
    _p: [u8; 0],
}
#[repr(C)]
struct RawRenderContext {
    _p: [u8; 0],
}

#[repr(C)]
struct RenderParam {
    kind: c_int,
    data: *mut c_void,
}

#[repr(C)]
struct OpenGlInitParams {
    get_proc_address: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void,
    get_proc_address_ctx: *mut c_void,
}

#[repr(C)]
struct OpenGlFbo {
    fbo: c_int,
    w: c_int,
    h: c_int,
    internal_format: c_int,
}

#[repr(C)]
struct RawEvent {
    event_id: c_int,
    error: c_int,
    reply_userdata: u64,
    data: *mut c_void,
}

#[repr(C)]
struct RawEventProperty {
    name: *const c_char,
    format: c_int,
    data: *mut c_void,
}

#[link(name = "mpv")]
unsafe extern "C" {
    fn mpv_create() -> *mut RawHandle;
    fn mpv_initialize(ctx: *mut RawHandle) -> c_int;
    fn mpv_terminate_destroy(ctx: *mut RawHandle);
    fn mpv_set_option_string(ctx: *mut RawHandle, name: *const c_char, data: *const c_char) -> c_int;
    fn mpv_command(ctx: *mut RawHandle, args: *mut *const c_char) -> c_int;
    fn mpv_set_property(ctx: *mut RawHandle, name: *const c_char, format: c_int, data: *mut c_void) -> c_int;
    fn mpv_get_property(ctx: *mut RawHandle, name: *const c_char, format: c_int, data: *mut c_void) -> c_int;
    fn mpv_observe_property(ctx: *mut RawHandle, id: u64, name: *const c_char, format: c_int) -> c_int;
    fn mpv_wait_event(ctx: *mut RawHandle, timeout: f64) -> *mut RawEvent;
    fn mpv_set_wakeup_callback(ctx: *mut RawHandle, cb: Option<unsafe extern "C" fn(*mut c_void)>, d: *mut c_void);
    fn mpv_error_string(error: c_int) -> *const c_char;

    fn mpv_render_context_create(res: *mut *mut RawRenderContext, mpv: *mut RawHandle, params: *mut RenderParam) -> c_int;
    fn mpv_render_context_set_update_callback(
        ctx: *mut RawRenderContext,
        cb: Option<unsafe extern "C" fn(*mut c_void)>,
        d: *mut c_void,
    );
    fn mpv_render_context_update(ctx: *mut RawRenderContext) -> u64;
    fn mpv_render_context_render(ctx: *mut RawRenderContext, params: *mut RenderParam) -> c_int;
    fn mpv_render_context_free(ctx: *mut RawRenderContext);
}

const FORMAT_FLAG: c_int = 3;
const FORMAT_DOUBLE: c_int = 5;
const EVENT_NONE: c_int = 0;
const EVENT_SHUTDOWN: c_int = 1;
const EVENT_END_FILE: c_int = 7;
const EVENT_FILE_LOADED: c_int = 8;
const EVENT_PLAYBACK_RESTART: c_int = 21;
const EVENT_PROPERTY_CHANGE: c_int = 22;
const PARAM_API_TYPE: c_int = 1;
const PARAM_OPENGL_INIT_PARAMS: c_int = 2;
const PARAM_OPENGL_FBO: c_int = 3;
const PARAM_FLIP_Y: c_int = 4;
const UPDATE_FRAME: u64 = 1;

pub enum Event {
    FileLoaded,
    EndFile,
    PlaybackRestart,
    Shutdown,
    Double(String, f64),
    Flag(String, bool),
}

pub type ProcAddress = dyn Fn(&CStr) -> *const c_void;

type Callback = Box<dyn Fn() + Send + Sync>;

pub struct Mpv {
    handle: *mut RawHandle,
    render: *mut RawRenderContext,
    wakeup: *mut Callback,
}

unsafe extern "C" fn trampoline(data: *mut c_void) {
    let cb = unsafe { &*(data as *const Callback) };
    cb();
}

unsafe extern "C" fn proc_address(ctx: *mut c_void, name: *const c_char) -> *mut c_void {
    let f = unsafe { &*(ctx as *const &ProcAddress) };
    f(unsafe { CStr::from_ptr(name) }) as *mut c_void
}

fn cstr(s: &str) -> CString {
    CString::new(s).expect("string without NUL")
}

fn check(code: c_int, what: &str) -> Result<(), String> {
    if code >= 0 {
        return Ok(());
    }
    let msg = unsafe { CStr::from_ptr(mpv_error_string(code)) }.to_string_lossy();
    Err(format!("{what}: {msg}"))
}

impl Mpv {
    /// Must be called with the GL context current. `wakeup` runs on mpv threads.
    pub fn new(get_proc: &ProcAddress, wakeup: impl Fn() + Send + Sync + 'static) -> Result<Self, String> {
        unsafe {
            let handle = mpv_create();
            if handle.is_null() {
                return Err("mpv_create failed".into());
            }
            let wakeup: *mut Callback = Box::into_raw(Box::new(Box::new(wakeup)));
            let mut mpv = Mpv { handle, render: ptr::null_mut(), wakeup };
            for (k, v) in [
                ("vo", "libmpv"),
                ("hwdec", "auto-safe"),
                ("keep-open", "yes"),
                ("idle", "yes"),
                ("pause", "yes"),
                ("hr-seek", "yes"),
                ("hr-seek-framedrop", "no"),
                ("input-default-bindings", "no"),
                ("input-vo-keyboard", "no"),
                ("osc", "no"),
                ("osd-level", "0"),
                ("terminal", "no"),
                ("config", "no"),
                ("audio-client-name", "vtrim"),
                ("background-color", "#000000"),
            ] {
                mpv_set_option_string(handle, cstr(k).as_ptr(), cstr(v).as_ptr());
            }
            check(mpv_initialize(handle), "mpv_initialize")?;

            let api = cstr("opengl");
            let ctx_ref: &ProcAddress = get_proc;
            let mut init = OpenGlInitParams {
                get_proc_address: proc_address,
                get_proc_address_ctx: &ctx_ref as *const &ProcAddress as *mut c_void,
            };
            let mut params = [
                RenderParam { kind: PARAM_API_TYPE, data: api.as_ptr() as *mut c_void },
                RenderParam { kind: PARAM_OPENGL_INIT_PARAMS, data: &mut init as *mut _ as *mut c_void },
                RenderParam { kind: 0, data: ptr::null_mut() },
            ];
            check(
                mpv_render_context_create(&mut mpv.render, handle, params.as_mut_ptr()),
                "mpv_render_context_create",
            )?;
            mpv_render_context_set_update_callback(mpv.render, Some(trampoline), wakeup as *mut c_void);
            mpv_set_wakeup_callback(handle, Some(trampoline), wakeup as *mut c_void);

            for (i, (name, fmt)) in [
                ("time-pos", FORMAT_DOUBLE),
                ("duration", FORMAT_DOUBLE),
                ("pause", FORMAT_FLAG),
                ("container-fps", FORMAT_DOUBLE),
                ("video-params/aspect", FORMAT_DOUBLE),
            ]
            .into_iter()
            .enumerate()
            {
                mpv_observe_property(handle, i as u64, cstr(name).as_ptr(), fmt);
            }
            Ok(mpv)
        }
    }

    pub fn command(&self, args: &[&str]) {
        let owned: Vec<CString> = args.iter().map(|a| cstr(a)).collect();
        let mut ptrs: Vec<*const c_char> = owned.iter().map(|c| c.as_ptr()).collect();
        ptrs.push(ptr::null());
        unsafe { mpv_command(self.handle, ptrs.as_mut_ptr()) };
    }

    pub fn set_pause(&self, paused: bool) {
        let mut flag: c_int = paused as c_int;
        unsafe {
            mpv_set_property(self.handle, cstr("pause").as_ptr(), FORMAT_FLAG, &mut flag as *mut _ as *mut c_void)
        };
    }

    pub fn get_double(&self, name: &str) -> Option<f64> {
        let mut v = 0f64;
        let r = unsafe { mpv_get_property(self.handle, cstr(name).as_ptr(), FORMAT_DOUBLE, &mut v as *mut _ as *mut c_void) };
        (r >= 0).then_some(v)
    }

    pub fn poll_event(&self) -> Option<Event> {
        loop {
            let ev = unsafe { &*mpv_wait_event(self.handle, 0.0) };
            match ev.event_id {
                EVENT_NONE => return None,
                EVENT_SHUTDOWN => return Some(Event::Shutdown),
                EVENT_FILE_LOADED => return Some(Event::FileLoaded),
                EVENT_END_FILE => return Some(Event::EndFile),
                EVENT_PLAYBACK_RESTART => return Some(Event::PlaybackRestart),
                EVENT_PROPERTY_CHANGE => {
                    let p = unsafe { &*(ev.data as *const RawEventProperty) };
                    if p.data.is_null() {
                        continue;
                    }
                    let name = unsafe { CStr::from_ptr(p.name) }.to_string_lossy().into_owned();
                    match p.format {
                        FORMAT_DOUBLE => return Some(Event::Double(name, unsafe { *(p.data as *const f64) })),
                        FORMAT_FLAG => return Some(Event::Flag(name, unsafe { *(p.data as *const c_int) } != 0)),
                        _ => continue,
                    }
                }
                _ => continue,
            }
        }
    }

    /// Returns true when a new frame should be rendered.
    pub fn needs_render(&self) -> bool {
        unsafe { mpv_render_context_update(self.render) & UPDATE_FRAME != 0 }
    }

    pub fn render(&self, fbo: u32, w: i32, h: i32) {
        let mut target = OpenGlFbo { fbo: fbo as c_int, w, h, internal_format: 0 };
        let mut flip: c_int = 0;
        let mut params = [
            RenderParam { kind: PARAM_OPENGL_FBO, data: &mut target as *mut _ as *mut c_void },
            RenderParam { kind: PARAM_FLIP_Y, data: &mut flip as *mut _ as *mut c_void },
            RenderParam { kind: 0, data: ptr::null_mut() },
        ];
        unsafe { mpv_render_context_render(self.render, params.as_mut_ptr()) };
    }

    /// Must be called with the GL context current.
    pub fn destroy(&mut self) {
        unsafe {
            if !self.render.is_null() {
                mpv_render_context_free(self.render);
                self.render = ptr::null_mut();
            }
            if !self.handle.is_null() {
                mpv_terminate_destroy(self.handle);
                self.handle = ptr::null_mut();
                drop(Box::from_raw(self.wakeup));
            }
        }
    }
}

impl Drop for Mpv {
    fn drop(&mut self) {
        self.destroy();
    }
}
