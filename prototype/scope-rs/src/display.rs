//! Straight to the panel: KMS mode setting, a GBM surface, and an OpenGL ES 3.1 context
//! through EGL. No compositor, no SDL.

use std::fs::{File, OpenOptions};
use std::os::fd::{AsFd, BorrowedFd};

use drm::control::{connector, crtc, framebuffer, property, Device as ControlDevice, Mode, ModeTypeFlags, PageFlipFlags};
use drm::Device as BasicDevice;
use gbm::{AsRaw, BufferObject, BufferObjectFlags, Device as GbmDevice, Format, Surface};
use khronos_egl as egl;

pub struct Card(File);

impl AsFd for Card {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}
impl BasicDevice for Card {}
impl ControlDevice for Card {}

pub struct Display {
    gbm: GbmDevice<Card>,
    surface: Surface<()>,
    egl: egl::Instance<egl::Static>,
    egl_display: egl::Display,
    egl_surface: egl::Surface,
    crtc: crtc::Handle,
    conn: connector::Handle,
    mode: Mode,
    front: Option<(BufferObject<()>, framebuffer::Handle)>,
    pub width: u32,
    pub height: u32,
    /// The panel is mounted upside down (the kernel's panel_orientation): scan out rotated 180°.
    upside_down: bool,
}

const GBM_PLATFORM: egl::Enum = 0x31D7; // EGL_PLATFORM_GBM_KHR
const ROTATE_0: u64 = 1 << 0; // DRM_MODE_ROTATE_*
const ROTATE_180: u64 = 1 << 2;

fn find_output(card: &Card) -> Option<(connector::Handle, crtc::Handle, Mode)> {
    let res = card.resource_handles().ok()?;
    for &c in res.connectors() {
        let info = card.get_connector(c, false).ok()?;
        if info.state() != connector::State::Connected || info.modes().is_empty() {
            continue;
        }
        let mode = *info
            .modes()
            .iter()
            .find(|m| m.mode_type().contains(ModeTypeFlags::PREFERRED))
            .unwrap_or(&info.modes()[0]);
        let encoders = info.current_encoder().into_iter().chain(info.encoders().iter().copied());
        for e in encoders {
            let Ok(enc) = card.get_encoder(e) else { continue };
            if let Some(crtc) = enc.crtc() {
                return Some((c, crtc, mode));
            }
            if let Some(&crtc) = res.filter_crtcs(enc.possible_crtcs()).first() {
                return Some((c, crtc, mode));
            }
        }
    }
    None
}

fn upside_down(card: &Card, conn: connector::Handle) -> bool {
    let Ok(props) = card.get_properties(conn) else { return false };
    let (ids, vals) = props.as_props_and_values();
    for (&id, &val) in ids.iter().zip(vals) {
        let Ok(info) = card.get_property(id) else { continue };
        if info.name().to_str() != Ok("panel orientation") {
            continue;
        }
        if let property::ValueType::Enum(e) = info.value_type() {
            let (_, values) = e.values();
            return values.iter().any(|v| v.value() == val && v.name().to_str() == Ok("Upside Down"));
        }
    }
    false
}

/// Set the rotation of the planes scanning out on `crtc`. Always set explicitly: the
/// console (or a previous client) may have left one behind.
fn rotate_planes(card: &impl ControlDevice, crtc: crtc::Handle, rotation: u64) -> Result<(), String> {
    let planes = card.plane_handles().map_err(|e| format!("planes: {e}"))?;
    for &p in planes.iter() {
        let Ok(info) = card.get_plane(p) else { continue };
        if info.crtc() != Some(crtc) || info.framebuffer().is_none() {
            continue;
        }
        let Ok(props) = card.get_properties(p) else { continue };
        let (ids, _) = props.as_props_and_values();
        for &id in ids {
            if card.get_property(id).is_ok_and(|i| i.name().to_str() == Ok("rotation")) {
                card.set_property(p, id, rotation).map_err(|e| format!("plane rotation: {e}"))?;
            }
        }
    }
    Ok(())
}

impl Drop for Display {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl Display {
    pub fn open() -> Result<Display, String> {
        // The display controller is whichever card has a connected output (card1 on a Pi 5).
        let mut found = None;
        for i in 0..8 {
            let Ok(f) = OpenOptions::new().read(true).write(true).open(format!("/dev/dri/card{i}")) else { continue };
            let card = Card(f);
            if let Some(out) = find_output(&card) {
                found = Some((card, out));
                break;
            }
        }
        let (card, (conn, crtc, mode)) = found.ok_or("no connected display")?;
        card.set_client_capability(drm::ClientCapability::UniversalPlanes, true)
            .map_err(|e| format!("universal planes: {e}"))?;
        let upside_down = upside_down(&card, conn);
        let (w, h) = mode.size();
        let (width, height) = (w as u32, h as u32);

        let gbm = GbmDevice::new(card).map_err(|e| format!("gbm: {e}"))?;
        let surface = gbm
            .create_surface::<()>(width, height, Format::Xrgb8888, BufferObjectFlags::SCANOUT | BufferObjectFlags::RENDERING)
            .map_err(|e| format!("gbm surface: {e}"))?;

        let egl = egl::Instance::new(egl::Static);
        let egl_display = unsafe {
            egl.get_platform_display(GBM_PLATFORM, gbm.as_raw() as *mut _, &[egl::ATTRIB_NONE])
        }
        .map_err(|e| format!("eglGetPlatformDisplay: {e}"))?;
        egl.initialize(egl_display).map_err(|e| format!("eglInitialize: {e}"))?;
        egl.bind_api(egl::OPENGL_ES_API).map_err(|e| format!("eglBindAPI: {e}"))?;

        let attrs = [
            egl::RED_SIZE, 8, egl::GREEN_SIZE, 8, egl::BLUE_SIZE, 8, egl::ALPHA_SIZE, 0,
            egl::RENDERABLE_TYPE, egl::OPENGL_ES3_BIT, egl::SURFACE_TYPE, egl::WINDOW_BIT, egl::NONE,
        ];
        let mut configs = Vec::with_capacity(64);
        egl.choose_config(egl_display, &attrs, &mut configs).map_err(|e| format!("eglChooseConfig: {e}"))?;
        let xrgb = Format::Xrgb8888 as i32;
        let config = *configs
            .iter()
            .find(|&&c| egl.get_config_attrib(egl_display, c, egl::NATIVE_VISUAL_ID).ok() == Some(xrgb))
            .ok_or("no EGL config for XRGB8888")?;
        let ctx_attrs = [egl::CONTEXT_MAJOR_VERSION, 3, egl::CONTEXT_MINOR_VERSION, 1, egl::NONE];
        let context = egl
            .create_context(egl_display, config, None, &ctx_attrs)
            .map_err(|e| format!("eglCreateContext: {e}"))?;
        let egl_surface = unsafe {
            egl.create_window_surface(egl_display, config, surface.as_raw() as egl::NativeWindowType, None)
        }
        .map_err(|e| format!("eglCreateWindowSurface: {e}"))?;
        egl.make_current(egl_display, Some(egl_surface), Some(egl_surface), Some(context))
            .map_err(|e| format!("eglMakeCurrent: {e}"))?;
        egl.swap_interval(egl_display, 1).ok();

        Ok(Display {
            gbm, surface, egl, egl_display, egl_surface, crtc, conn, mode, front: None, width, height, upside_down,
        })
    }

    pub fn gl(&self) -> glow::Context {
        unsafe {
            glow::Context::from_loader_function(|name| {
                self.egl.get_proc_address(name).map_or(std::ptr::null(), |f| f as *const _)
            })
        }
    }

    /// Take our framebuffer off the display and free it ourselves, so the kernel doesn't
    /// have to tear it down when we close (its clean-up path on exit can oops on vc4).
    pub fn shutdown(&mut self) {
        if let Some((bo, fb)) = self.front.take() {
            let _ = self.gbm.set_crtc(self.crtc, None, (0, 0), &[], None);
            let _ = self.gbm.destroy_framebuffer(fb);
            drop(bo);
        }
    }

    /// Show the frame just drawn, waiting for the flip (vsync).
    pub fn present(&mut self) -> Result<(), String> {
        self.egl.swap_buffers(self.egl_display, self.egl_surface).map_err(|e| format!("eglSwapBuffers: {e}"))?;
        let bo = unsafe { self.surface.lock_front_buffer() }.map_err(|e| format!("lock front buffer: {e}"))?;
        let fb = self.gbm.add_framebuffer(&bo, 24, 32).map_err(|e| format!("add framebuffer: {e}"))?;
        if self.front.is_none() {
            self.gbm
                .set_crtc(self.crtc, Some(fb), (0, 0), &[self.conn], Some(self.mode))
                .map_err(|e| format!("set crtc: {e}"))?;
            rotate_planes(&self.gbm, self.crtc, if self.upside_down { ROTATE_180 } else { ROTATE_0 })?;
        } else {
            self.gbm.page_flip(self.crtc, fb, PageFlipFlags::EVENT, None).map_err(|e| format!("page flip: {e}"))?;
            // Blocks until the flip completes.
            for _ in self.gbm.receive_events().map_err(|e| format!("drm events: {e}"))? {}
        }
        if let Some((old_bo, old_fb)) = self.front.replace((bo, fb)) {
            let _ = self.gbm.destroy_framebuffer(old_fb);
            drop(old_bo); // back to the GBM surface for reuse
        }
        Ok(())
    }
}
