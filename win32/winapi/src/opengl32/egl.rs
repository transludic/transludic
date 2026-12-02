//! Native GL context for headless runs: EGL on Mesa's surfaceless platform, which renders on
//! a GPU render node without any display (frames are read back, see super::swap_buffers).
//! GLES 3.0 has the same feature set as WebGL2, so native runs exercise the web renderer.

use khronos_egl as egl;

pub fn create() -> Result<glow::Context, String> {
    // Defaults that keep it headless: no display server, and Mesa rather than a vendor
    // library that may not support the surfaceless platform. Set before EGL loads.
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
    }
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
            None,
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
