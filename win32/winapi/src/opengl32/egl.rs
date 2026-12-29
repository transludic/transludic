//! Native GL context for headless runs: EGL on Mesa's surfaceless platform, which renders on
//! a GPU render node without any display (frames are read back, see super::swap_buffers).
//! GLES 3.0 has the same feature set as WebGL2, so native runs exercise the web renderer.

use khronos_egl as egl;

/// Defaults that keep it headless: no display server, and Mesa rather than a vendor library
/// that may not support the surfaceless platform; plus NVIDIA's threaded GL, which only takes
/// effect when the user points __EGL_VENDOR_LIBRARY_FILENAMES at NVIDIA's vendor json (Mesa's
/// is pinned here otherwise). Set before EGL loads (the drivers read them when they
/// initialize); a variable already set is kept. Child processes (CreateProcess's pe-interp)
/// inherit what is set here and log it as the user's.
///
/// Run once per process, from create/create_core when the first EGL context is made (not at
/// program startup: SDL's own window renderer, made by CreateWindow before that, must not see
/// these variables, or its present could move to another GPU; review round 2, issue 2302).
fn set_env_defaults() -> EnvDefaults {
    // SAFETY: setenv must not race a getenv on another thread. The caller (create/create_core,
    // on the thread making the first context) owns that precondition, as before issue 2302:
    // other threads may exist then, which is the open race of issue 2337.
    unsafe {
        if std::env::var_os("EGL_PLATFORM").is_none() {
            std::env::set_var("EGL_PLATFORM", "surfaceless");
        }
        if std::env::var_os("DRI_PRIME").is_none() {
            if let Some(slot) = mesa_render_node() {
                std::env::set_var("DRI_PRIME", slot);
            }
        }
        let mesa = "/usr/share/glvnd/egl_vendor.d/50_mesa.json";
        if std::env::var_os("__EGL_VENDOR_LIBRARY_FILENAMES").is_none()
            && std::path::Path::new(mesa).exists()
        {
            std::env::set_var("__EGL_VENDOR_LIBRARY_FILENAMES", mesa);
        }
        let cur = std::env::var_os(THREADED_OPT);
        let defaulted = threaded_opt_default(cur.as_deref());
        if let Some(v) = defaulted {
            std::env::set_var(THREADED_OPT, v);
        }
        EnvDefaults {
            threaded_opt: defaulted
                .map(str::to_string)
                .or_else(|| cur.map(|c| c.to_string_lossy().into_owned())),
            threaded_opt_defaulted: defaulted.is_some(),
            vendor: std::env::var("__EGL_VENDOR_LIBRARY_FILENAMES").ok(),
        }
    }
}

/// What set_env_defaults found and did, for create/create_core's log line (it can't log
/// itself: at program startup the logger isn't up yet).
#[derive(Debug, PartialEq)]
struct EnvDefaults {
    /// __GL_THREADED_OPTIMIZATIONS's effective value (None: unset).
    threaded_opt: Option<String>,
    /// Whether set_env_defaults set it (else it was the user's, or the parent process's).
    threaded_opt_defaulted: bool,
    /// The EGL vendor json glvnd will load (None: glvnd's own search).
    vendor: Option<String>,
}

static ENV_DEFAULTS: std::sync::OnceLock<EnvDefaults> = std::sync::OnceLock::new();

fn env_defaults() -> &'static EnvDefaults {
    ENV_DEFAULTS.get_or_init(set_env_defaults)
}

/// The tests' entry: the EGL environment defaults without making a context.
#[cfg(test)]
pub(crate) fn init_env_defaults() {
    env_defaults();
}

/// The log line create/create_core write once EGL is up.
fn log_env(api: &str) {
    let d = env_defaults();
    log::info!(
        "EGL {api}: {THREADED_OPT}={} ({}); vendor {}",
        d.threaded_opt.as_deref().unwrap_or("unset"),
        if d.threaded_opt_defaulted {
            "defaulted by Theseus"
        } else {
            "as set at launch"
        },
        d.vendor.as_deref().unwrap_or("glvnd's search")
    );
}

/// NVIDIA's driver moves GL work onto a thread of its own with this set to 1 (NVIDIA Linux
/// driver README, "Threaded Optimizations"; off by default). Measured on Crysis (issue 2302,
/// deusex-web traces/crystc-NOTES.md, cryslane8): 35.9 -> 46.9 and 45.4 -> 53.9 presents/s,
/// main thread 24.1 -> 17.6 ms/present, same frames. Other drivers ignore it. Interim until
/// the d3d9 command stream (issue 2298) takes GL off the game thread. Mesa's glthread
/// (mesa_glthread=true) is deliberately not set: no win on iris (cryslane10), radeonsi untested.
const THREADED_OPT: &str = "__GL_THREADED_OPTIMIZATIONS";

/// The value set_env_defaults gives __GL_THREADED_OPTIMIZATIONS: "1" when unset; any value
/// already there ("0", or even "") is the user's choice and kept.
fn threaded_opt_default(cur: Option<&std::ffi::OsStr>) -> Option<&'static str> {
    match cur {
        None => Some("1"),
        Some(_) => None,
    }
}

#[cfg(test)]
#[path = "egl_env_tests.rs"]
mod egl_env_tests;

// One native GLES context per drawing thread. Their GL texture names must denote
// the same objects when WGL moves a context or shares its lists. Keep the first
// front's context alive, as create() already does for every EGL context.
static FRONT: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
thread_local! {
    static GLES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(super) fn note_front() {
    let handle = GLES.get();
    if handle != 0 {
        let _ = FRONT.set(handle);
    }
}

pub fn create() -> Result<glow::Context, String> {
    create_gles(None)
}

pub(super) fn create_front() -> Result<glow::Context, String> {
    // SAFETY: the handle is an EGLContext created below on this process's default
    // display. It is never destroyed. EGL accepts a context current on another
    // thread as share_context, and the new context is current only here.
    let share = FRONT
        .get()
        .map(|&h| unsafe { egl::Context::from_ptr(h as *mut _) });
    create_gles(share)
}

fn create_gles(share: Option<egl::Context>) -> Result<glow::Context, String> {
    env_defaults();
    let egl = unsafe { egl::DynamicInstance::<egl::EGL1_4>::load_required() }
        .map_err(|e| format!("libEGL: {e}"))?;
    // The library stays loaded for the life of the process.
    let egl: &'static egl::DynamicInstance<egl::EGL1_4> = Box::leak(Box::new(egl));
    let display = unsafe { egl.get_display(egl::DEFAULT_DISPLAY) }.ok_or("no EGL display")?;
    egl.initialize(display)
        .map_err(|e| format!("eglInitialize: {e}"))?;
    egl.bind_api(egl::OPENGL_ES_API)
        .map_err(|e| format!("eglBindAPI: {e}"))?;
    let config = egl
        .choose_first_config(
            display,
            &[
                egl::RENDERABLE_TYPE,
                egl::OPENGL_ES3_BIT,
                egl::SURFACE_TYPE,
                egl::PBUFFER_BIT,
                egl::NONE,
            ],
        )
        .map_err(|e| format!("eglChooseConfig: {e}"))?
        .ok_or("no GLES3 config")?;
    let context = egl
        .create_context(
            display,
            config,
            share,
            &[egl::CONTEXT_CLIENT_VERSION, 3, egl::NONE],
        )
        .map_err(|e| format!("eglCreateContext: {e}"))?;
    egl.make_current(display, None, None, Some(context))
        .map_err(|e| format!("eglMakeCurrent: {e}"))?;
    let gl = unsafe {
        glow::Context::from_loader_function_cstr(|name| {
            egl.get_proc_address(name.to_str().unwrap_or(""))
                .map_or(std::ptr::null(), |p| p as *const _)
        })
    };
    // Which GPU and driver render (timings depend on it).
    use glow::HasContext;
    log::info!(
        "EGL: {} ({})",
        unsafe { gl.get_parameter_string(glow::RENDERER) },
        unsafe { gl.get_parameter_string(glow::VERSION) }
    );
    log_env("GLES");
    GLES.set(context.as_ptr() as usize);
    Ok(gl)
}

/// The first GPU render node Mesa can drive (not NVIDIA's proprietary driver), as a DRI_PRIME
/// value: Mesa's surfaceless platform otherwise stops at the first node, whatever it is.
fn mesa_render_node() -> Option<String> {
    let mut nodes: Vec<_> = std::fs::read_dir("/sys/class/drm")
        .ok()?
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("renderD"))
        .map(|e| e.path())
        .collect();
    nodes.sort();
    nodes.iter().find_map(|n| {
        let vendor = std::fs::read_to_string(n.join("device/vendor")).ok()?;
        if vendor.trim() == "0x10de" {
            return None;
        }
        let uevent = std::fs::read_to_string(n.join("device/uevent")).ok()?;
        let slot = uevent
            .lines()
            .find_map(|l| l.strip_prefix("PCI_SLOT_NAME="))?;
        Some(format!("pci-{}", slot.replace([':', '.'], "_")))
    })
}

/// A desktop OpenGL 4.5 core context (no display, as `create`), for the native WebGPU player
/// (webgpu/native.rs), with a loader for entry points glow doesn't wrap.
pub fn create_core() -> Result<(glow::Context, impl Fn(&str) -> *const std::ffi::c_void), String> {
    env_defaults();
    let egl = unsafe { egl::DynamicInstance::<egl::EGL1_4>::load_required() }
        .map_err(|e| format!("libEGL: {e}"))?;
    let egl: &'static egl::DynamicInstance<egl::EGL1_4> = Box::leak(Box::new(egl));
    let display = unsafe { egl.get_display(egl::DEFAULT_DISPLAY) }.ok_or("no EGL display")?;
    egl.initialize(display)
        .map_err(|e| format!("eglInitialize: {e}"))?;
    egl.bind_api(egl::OPENGL_API)
        .map_err(|e| format!("eglBindAPI(OpenGL): {e}"))?;
    let config = egl
        .choose_first_config(
            display,
            &[
                egl::RENDERABLE_TYPE,
                egl::OPENGL_BIT,
                egl::SURFACE_TYPE,
                egl::PBUFFER_BIT,
                egl::NONE,
            ],
        )
        .map_err(|e| format!("eglChooseConfig: {e}"))?
        .ok_or("no OpenGL config")?;
    // EGL_CONTEXT_MAJOR_VERSION, MINOR_VERSION, OPENGL_PROFILE_MASK (core).
    let context = egl
        .create_context(
            display,
            config,
            None,
            &[0x3098, 4, 0x30FB, 5, 0x30FD, 1, egl::NONE],
        )
        .map_err(|e| format!("eglCreateContext(GL 4.5 core): {e}"))?;
    egl.make_current(display, None, None, Some(context))
        .map_err(|e| format!("eglMakeCurrent: {e}"))?;
    let load = move |name: &str| {
        egl.get_proc_address(name)
            .map_or(std::ptr::null(), |p| p as *const std::ffi::c_void)
    };
    let gl = unsafe {
        glow::Context::from_loader_function_cstr(|name| load(name.to_str().unwrap_or("")))
    };
    use glow::HasContext;
    log::info!(
        "EGL core: {} ({})",
        unsafe { gl.get_parameter_string(glow::RENDERER) },
        unsafe { gl.get_parameter_string(glow::VERSION) }
    );
    log_env("core");
    // GPU_MEMORY_INFO_DEDICATED_VIDMEM_NVX, in KiB (the extension's text, Khronos registry). GLES
    // contexts (create_gles) don't have it, so only this one tells.
    if gl.supported_extensions().contains("GL_NVX_gpu_memory_info") {
        crate::cpu_info::note_card_memory(unsafe { gl.get_parameter_i32(0x9047) });
    }
    Ok((gl, load))
}
