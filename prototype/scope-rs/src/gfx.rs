//! The GPU pipeline (OpenGL ES 3.1):
//!   1. phosphor: a half-float buffer that decays exponentially every frame;
//!   2. beam: each sample-to-sample segment is drawn as a Gaussian line integral,
//!      so a fast-moving beam deposits less light than a slow one, as on a real CRT;
//!   3. bloom: two blurred mip levels of the phosphor for the glow;
//!   4. composite: curved CRT glass, edge-lit graticule, vignette.
//! All passes work in screen pixels with the origin at the top left; textures are
//! sampled with uv = (x / W, 1 - y / H).

use glow::{HasContext, NativeFramebuffer, NativeProgram, NativeTexture, NativeVertexArray};
use image::RgbaImage;

use crate::card::{Card, Marquee};
use crate::idle::Effect;
use crate::scopes::{Traces, MAX_POINTS};
use crate::text::flipped_bytes;
use crate::trace::{Path, VEC_POINTS};

const VEC_TEX_W: usize = 2048; // points texture width
const VEC_INTRO: f32 = 2.0; // seconds to trace a new picture the first time
const ART_IN: f64 = 0.4; // a new cover fades in over this long,
const ART_HOLD: f64 = 3.0; // is shown alone until this point, then traced over and faded out
const ART_OUT: f64 = 5.0;
const ART_DISMISS: f64 = 0.8; // seconds to fade a cover out early
const MARQUEE_PAUSE: f64 = 1.5; // a title too long to fit waits this long after the cover appears,
const MARQUEE_SPEED: f64 = 60.0; // then scrolls at this many px/s,
const MARQUEE_PERSIST: f32 = 25.0; // with a short phosphor decay (ms) so moving type doesn't smear
const MOVING_PERSIST: f32 = 40.0; // likewise for a moving screen saver (ms)
const MARQUEE_EDGE: f32 = 24.0; // px of soft fade at each end of the strip
const BG: [f32; 3] = [2.0 / 255.0, 8.0 / 255.0, 4.0 / 255.0];

const QUAD: &str = include_str!("shaders/beam_quad.glsl");

pub type Rect = [f32; 4]; // x, y, w, h in screen px

pub struct Settings {
    pub persistence: f32,
    pub beam: f32,
    pub curvature: f32,
    pub vector_refresh: f32,
    pub vector_persistence: f32,
    pub vector_intensity: f32,
    pub vector_beam: f32,
    pub vector_glow: f32,
    pub tint: [f32; 3],
}

struct Target {
    tex: NativeTexture,
    fbo: NativeFramebuffer,
    w: i32,
    h: i32,
}

struct Points {
    tex: NativeTexture,
    count: usize,
    spacing: f32,
}

struct ScrollingTitle {
    tex: NativeTexture,
    points: Points,
    loop_w: f32,
}

pub struct Renderer {
    gl: glow::Context,
    s: Settings,
    w: i32,
    h: i32,
    vec_origin: [f32; 2],
    vec_rect: Rect,
    base_vector_intensity: f32,
    vec_box: f32,
    phos: Target,
    b4: [Target; 2],
    b8: [Target; 2],
    traces: NativeTexture, // MAX_POINTS x 2 points (RG, screen px), a row per tube
    overlays: Vec<NativeTexture>,
    mode: usize, // which overlay
    blank: NativeTexture,
    tri: NativeVertexArray,
    empty: NativeVertexArray,
    p_decay: NativeProgram,
    p_down: NativeProgram,
    p_blur: NativeProgram,
    p_comp: NativeProgram,
    p_beam: NativeProgram,
    p_vec: NativeProgram,

    points: Option<Points>, // vector path
    vec_head: f32,          // beam position along the path, in points
    vec_period: f32,        // seconds per full redraw (slow on a new picture)
    vec_start: f64,         // when the beam starts tracing the current path
    art: Option<NativeTexture>,
    art_fit: Rect,
    pub art_shown: f64, // when the current cover arrived
    art_dismissed: Option<f64>, // when the cover was told to fade out early
    mq: Option<ScrollingTitle>,
    mq_rect: Rect,
    idle: (i32, f32), // burn-in saver effect and progress (see idle.rs)
    saver_tex: NativeTexture, // screen saver path, rewritten every frame
    saver: Option<Saver>,     // a screen saver drawing instead of the picture
}

struct Saver {
    moving: bool, // redrawn whole every frame under a short persistence, so motion stays crisp
    count: usize,
    spacing: f32,
    head: f32,
    period: f32,
    effect: (i32, f32),
    center: [f32; 2], // the effect's centre, in vec_box px
}

const SAVER_ROWS: usize = (VEC_POINTS + 4096) / VEC_TEX_W + 1;

unsafe fn compile(gl: &glow::Context, vs: &str, fs: &str) -> Result<NativeProgram, String> {
    let prog = gl.create_program()?;
    for (kind, src) in [(glow::VERTEX_SHADER, vs), (glow::FRAGMENT_SHADER, fs)] {
        let sh = gl.create_shader(kind)?;
        gl.shader_source(sh, &src.replace("//QUAD\n", QUAD));
        gl.compile_shader(sh);
        if !gl.get_shader_compile_status(sh) {
            return Err(gl.get_shader_info_log(sh));
        }
        gl.attach_shader(prog, sh);
    }
    gl.bind_attrib_location(prog, 0, "pos");
    gl.link_program(prog);
    if !gl.get_program_link_status(prog) {
        return Err(gl.get_program_info_log(prog));
    }
    Ok(prog)
}

unsafe fn texture(gl: &glow::Context, w: i32, h: i32, internal: u32, format: u32, ty: u32, data: Option<&[u8]>, filter: u32) -> NativeTexture {
    let t = gl.create_texture().unwrap();
    gl.bind_texture(glow::TEXTURE_2D, Some(t));
    gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
    gl.tex_image_2d(glow::TEXTURE_2D, 0, internal as i32, w, h, 0, format, ty, glow::PixelUnpackData::Slice(data));
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, filter as i32);
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, filter as i32);
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
    t
}

unsafe fn target(gl: &glow::Context, w: i32, h: i32) -> Target {
    let tex = texture(gl, w, h, glow::R16F, glow::RED, glow::HALF_FLOAT, None, glow::LINEAR);
    let fbo = gl.create_framebuffer().unwrap();
    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
    gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(tex), 0);
    gl.clear_color(0.0, 0.0, 0.0, 0.0);
    gl.clear(glow::COLOR_BUFFER_BIT);
    Target { tex, fbo, w, h }
}

/// An RGBA image as a mipmapped texture (rows flipped to GL's bottom-first layout).
unsafe fn image_texture(gl: &glow::Context, img: &RgbaImage, repeat_x: bool) -> NativeTexture {
    let (w, h) = (img.width() as i32, img.height() as i32);
    let t = texture(gl, w, h, glow::RGBA8, glow::RGBA, glow::UNSIGNED_BYTE, Some(&flipped_bytes(img)), glow::LINEAR);
    gl.generate_mipmap(glow::TEXTURE_2D);
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR_MIPMAP_LINEAR as i32);
    if repeat_x {
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::REPEAT as i32);
    }
    t
}

unsafe fn points_texture(gl: &glow::Context, path: &Path) -> Points {
    let rows = path.points.len().div_ceil(VEC_TEX_W);
    let mut data = vec![0f32; rows * VEC_TEX_W * 2];
    for (i, p) in path.points.iter().enumerate() {
        data[i * 2] = p[0];
        data[i * 2 + 1] = p[1];
    }
    let bytes: Vec<u8> = data.iter().flat_map(|f| f.to_ne_bytes()).collect();
    let tex = texture(gl, VEC_TEX_W as i32, rows as i32, glow::RG32F, glow::RG, glow::FLOAT, Some(&bytes), glow::NEAREST);
    Points { tex, count: path.points.len(), spacing: path.spacing }
}

// Uniform setters; a uniform the compiler dropped has no location and is skipped.
unsafe fn u1f(gl: &glow::Context, p: NativeProgram, name: &str, v: f32) {
    gl.uniform_1_f32(gl.get_uniform_location(p, name).as_ref(), v);
}
unsafe fn u2f(gl: &glow::Context, p: NativeProgram, name: &str, v: [f32; 2]) {
    gl.uniform_2_f32(gl.get_uniform_location(p, name).as_ref(), v[0], v[1]);
}
unsafe fn u3f(gl: &glow::Context, p: NativeProgram, name: &str, v: [f32; 3]) {
    gl.uniform_3_f32(gl.get_uniform_location(p, name).as_ref(), v[0], v[1], v[2]);
}
unsafe fn u4f(gl: &glow::Context, p: NativeProgram, name: &str, v: Rect) {
    gl.uniform_4_f32(gl.get_uniform_location(p, name).as_ref(), v[0], v[1], v[2], v[3]);
}
unsafe fn u1i(gl: &glow::Context, p: NativeProgram, name: &str, v: i32) {
    gl.uniform_1_i32(gl.get_uniform_location(p, name).as_ref(), v);
}
unsafe fn u4fv(gl: &glow::Context, p: NativeProgram, name: &str, v: &[Rect]) {
    let flat: Vec<f32> = v.iter().flatten().copied().collect();
    gl.uniform_4_f32_slice(gl.get_uniform_location(p, name).as_ref(), &flat);
}

impl Renderer {
    pub fn new(
        gl: glow::Context, s: Settings, size: (u32, u32), panels: [Rect; 2], vec_rect: Rect,
        vec_box: f32, overlays: &[RgbaImage],
    ) -> Result<Renderer, String> {
        let (w, h) = (size.0 as i32, size.1 as i32);
        unsafe {
            let fullscreen = include_str!("shaders/fullscreen.vert");
            let beam_fs = include_str!("shaders/beam.frag");
            let p_decay = compile(&gl, fullscreen, include_str!("shaders/decay.frag"))?;
            let p_down = compile(&gl, fullscreen, include_str!("shaders/down.frag"))?;
            let p_blur = compile(&gl, fullscreen, include_str!("shaders/blur.frag"))?;
            let p_comp = compile(&gl, fullscreen, include_str!("shaders/composite.frag"))?;
            let p_beam = compile(&gl, include_str!("shaders/beam.vert"), beam_fs)?;
            let p_vec = compile(&gl, include_str!("shaders/vector.vert"), beam_fs)?;

            let phos = target(&gl, w, h);
            let b4 = [target(&gl, w / 4, h / 4), target(&gl, w / 4, h / 4)];
            let b8 = [target(&gl, w / 8, h / 8), target(&gl, w / 8, h / 8)];
            let traces = texture(&gl, MAX_POINTS as i32, 2, glow::RG32F, glow::RG, glow::FLOAT, None, glow::NEAREST);
            let overlays = overlays
                .iter()
                .map(|o| texture(&gl, w, h, glow::RGBA8, glow::RGBA, glow::UNSIGNED_BYTE, Some(&flipped_bytes(o)), glow::LINEAR))
                .collect();
            let saver_tex =
                texture(&gl, VEC_TEX_W as i32, SAVER_ROWS as i32, glow::RG32F, glow::RG, glow::FLOAT, None, glow::NEAREST);
            let blank = texture(&gl, 1, 1, glow::RGBA8, glow::RGBA, glow::UNSIGNED_BYTE, Some(&[0; 4]), glow::LINEAR);

            let tri = gl.create_vertex_array()?;
            gl.bind_vertex_array(Some(tri));
            let vbo = gl.create_buffer()?;
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            let verts: [f32; 6] = [-1.0, -1.0, 3.0, -1.0, -1.0, 3.0];
            let bytes: Vec<u8> = verts.iter().flat_map(|f| f.to_ne_bytes()).collect();
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, &bytes, glow::STATIC_DRAW);
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 8, 0);
            let empty = gl.create_vertex_array()?;

            let (fw, fh) = (w as f32, h as f32);
            gl.use_program(Some(p_beam));
            u1i(&gl, p_beam, "points", 0);
            u2f(&gl, p_beam, "res", [fw, fh]);
            u1f(&gl, p_beam, "sigma", s.beam);
            gl.use_program(Some(p_vec));
            u1i(&gl, p_vec, "points", 0);
            u2f(&gl, p_vec, "res", [fw, fh]);
            u1f(&gl, p_vec, "sigma", s.vector_beam);
            gl.use_program(Some(p_decay));
            u4f(&gl, p_decay, "vecRect", vec_rect);
            u1f(&gl, p_decay, "height", fh);
            for p in [p_down, p_blur] {
                gl.use_program(Some(p));
                u1i(&gl, p, "src", 0);
            }
            gl.use_program(Some(p_comp));
            for (i, name) in ["phos", "bloom4", "bloom8", "overlay", "art", "marquee"].iter().enumerate() {
                u1i(&gl, p_comp, name, i as i32);
            }
            u1f(&gl, p_comp, "mqEdge", MARQUEE_EDGE);
            u2f(&gl, p_comp, "res", [fw, fh]);
            u4fv(&gl, p_comp, "panels", &[panels[0], vec_rect, panels[1]]);
            gl.uniform_1_f32_slice(gl.get_uniform_location(p_comp, "glowGain").as_ref(), &[1.0, s.vector_glow, 1.0]);
            u1f(&gl, p_comp, "curvature", s.curvature);
            u3f(&gl, p_comp, "tint", s.tint);
            u3f(&gl, p_comp, "bg", BG);

            let vec_origin = [vec_rect[0] + (vec_rect[2] - vec_box) / 2.0, vec_rect[1] + (vec_rect[3] - vec_box) / 2.0];
            Ok(Renderer {
                base_vector_intensity: s.vector_intensity, gl, s, w, h, vec_origin, vec_rect, vec_box, phos, b4, b8, traces, overlays, mode: 0, blank, tri, empty,
                p_decay, p_down, p_blur, p_comp, p_beam, p_vec,
                points: None, vec_head: 0.0, vec_period: VEC_INTRO, vec_start: 0.0,
                art: None, art_fit: [0.0, 0.0, 1.0, 1.0], art_shown: -1e9, art_dismissed: None, mq: None, mq_rect: [0.0; 4], idle: (0, 0.0), saver_tex, saver: None,
            })
        }
    }

    /// Show a card alone for a moment, then trace its path over it while it fades.
    /// With no card, trace `fallback` (the idle picture) straight away.
    pub fn set_art(&mut self, card: Option<&Card>, fallback: Option<&Path>, now: f64) {
        let gl = &self.gl;
        unsafe {
            if let Some(t) = self.art.take() {
                gl.delete_texture(t);
            }
            if let Some(mq) = self.mq.take() {
                gl.delete_texture(mq.tex);
                gl.delete_texture(mq.points.tex);
            }
            let image = card.and_then(|c| c.image.as_ref());
            self.art_dismissed = None;
            if let Some(img) = image {
                self.art = Some(image_texture(gl, img, false));
                self.art_fit = [self.vec_origin[0], self.vec_origin[1], img.width() as f32, img.height() as f32];
                self.art_shown = now;
            }
            self.vec_start = now + if image.is_some() { ART_HOLD } else { 0.0 };
            if let Some(Marquee { image, path, loop_w }) = card.and_then(|c| c.marquee.as_ref()) {
                self.mq = Some(ScrollingTitle {
                    tex: image_texture(gl, image, true),
                    points: points_texture(gl, path),
                    loop_w: *loop_w,
                });
                let h = image.height() as f32;
                self.mq_rect = [self.vec_origin[0], self.vec_origin[1] + self.vec_box - h, self.vec_box, h];
            }
        }
        let path = match card {
            Some(c) if c.path.is_some() || c.marquee.is_some() => c.path.as_ref(),
            Some(_) => fallback,
            None => fallback,
        };
        self.set_path(path, true);
    }

    /// Load a beam path; a new picture is traced slowly first.
    pub fn set_path(&mut self, path: Option<&Path>, intro: bool) {
        unsafe {
            if let Some(p) = self.points.take() {
                self.gl.delete_texture(p.tex);
            }
            self.points = path.map(|p| points_texture(&self.gl, p));
        }
        self.vec_head = 0.0;
        self.vec_period = if intro { VEC_INTRO } else { self.s.vector_refresh / 1000.0 };
    }

    fn marquee_scroll(&self, now: f64) -> f32 {
        // Starts with the text just clear of the left edge fade.
        let loop_w = self.mq.as_ref().map_or(1.0, |m| m.loop_w) as f64;
        (((now - self.art_shown - MARQUEE_PAUSE).max(0.0) * MARQUEE_SPEED - MARQUEE_EDGE as f64).rem_euclid(loop_w)) as f32
    }

    fn art_alpha(&self, now: f64) -> f32 {
        if self.art.is_none() {
            return 0.0;
        }
        let t = now - self.art_shown;
        let fade_in = (t / ART_IN).min(1.0);
        let out = ((t - ART_HOLD) / ART_OUT).clamp(0.0, 1.0);
        let early = self.art_dismissed.map_or(1.0, |d| 1.0 - ((now - d) / ART_DISMISS).clamp(0.0, 1.0));
        (fade_in * (1.0 - out * out * (3.0 - 2.0 * out)) * early) as f32
    }

    /// Whether the beam has started (or would have started) tracing the current picture.
    pub fn tracing(&self, now: f64) -> bool {
        now >= self.vec_start
    }

    /// Fade the cover out now, quickly, instead of while it's traced (the game takes over).
    pub fn dismiss_art(&mut self, now: f64) {
        if self.art_dismissed.is_none() {
            self.art_dismissed = Some(now);
        }
    }

    unsafe fn pass(&self, prog: NativeProgram, t: Option<&Target>) {
        let gl = &self.gl;
        match t {
            Some(t) => {
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(t.fbo));
                gl.viewport(0, 0, t.w, t.h);
            }
            None => {
                gl.bind_framebuffer(glow::FRAMEBUFFER, None);
                gl.viewport(0, 0, self.w, self.h);
            }
        }
        gl.use_program(Some(prog));
        gl.bind_vertex_array(Some(self.tri));
        gl.draw_arrays(glow::TRIANGLES, 0, 3);
    }

    unsafe fn bind(&self, unit: u32, t: NativeTexture) {
        self.gl.active_texture(glow::TEXTURE0 + unit);
        self.gl.bind_texture(glow::TEXTURE_2D, Some(t));
    }

    /// Phosphor colour (RGB 0-1).
    pub fn set_tint(&mut self, tint: [f32; 3]) {
        self.s.tint = tint;
        unsafe {
            self.gl.use_program(Some(self.p_comp));
            u3f(&self.gl, self.p_comp, "tint", tint);
        }
    }

    /// Vector display brightness, relative to the configured intensity.
    pub fn set_brightness(&mut self, b: f32) {
        self.s.vector_intensity = self.base_vector_intensity * b;
    }

    /// Which graticule to show (an index into the overlays given to new()).
    pub fn set_mode(&mut self, mode: usize) {
        self.mode = mode;
    }

    /// Take the vector picture apart: `progress` 0 (whole) to 1 (gone) with `effect`.
    pub fn set_idle(&mut self, effect: Effect, progress: f32) {
        self.idle = (effect as i32, progress);
    }

    /// Draw a screen saver `path` (in vec_box px) instead of the picture, or stop (None).
    /// `restart` starts a new drawing, sketched in over `sketch` s; otherwise the path
    /// replaces the previous frame's where the beam is. A `moving` drawing is redrawn whole
    /// every frame with a short persistence. `effect` applies as for set_idle.
    pub fn set_saver(
        &mut self, path: Option<&Path>, restart: bool, moving: bool, sketch: f32, effect: Effect, progress: f32,
        center: Option<[f32; 2]>,
    ) {
        let Some(path) = path else {
            self.saver = None;
            return;
        };
        let n = path.points.len().min(SAVER_ROWS * VEC_TEX_W);
        let rows = n.div_ceil(VEC_TEX_W);
        let mut data = vec![0f32; rows * VEC_TEX_W * 2];
        for (i, p) in path.points[..n].iter().enumerate() {
            data[i * 2] = p[0];
            data[i * 2 + 1] = p[1];
        }
        let bytes: Vec<u8> = data.iter().flat_map(|f| f.to_ne_bytes()).collect();
        unsafe {
            self.gl.bind_texture(glow::TEXTURE_2D, Some(self.saver_tex));
            self.gl.tex_sub_image_2d(
                glow::TEXTURE_2D, 0, 0, 0, VEC_TEX_W as i32, rows as i32, glow::RG, glow::FLOAT,
                glow::PixelUnpackData::Slice(Some(&bytes)),
            );
        }
        let refresh = self.s.vector_refresh / 1000.0;
        let (head, period) = match &self.saver {
            Some(s) if !restart && moving => (s.head, s.period), // how much is sketched in so far
            Some(s) if !restart => (s.head % n as f32, s.period),
            _ => (0.0, sketch.max(refresh)),
        };
        let center = center.unwrap_or([self.vec_box / 2.0; 2]);
        self.saver = Some(Saver { moving, count: n, spacing: path.spacing, head, period, effect: (effect as i32, progress), center });
    }

    /// Phosphor retention over a frame of `dt` s.
    pub fn keep(&self, dt: f32) -> f32 {
        (-dt * 1000.0 / self.s.persistence).exp()
    }

    /// Draw a frame with the side tubes' `traces` (None: beams off); `dt` is the frame time in s.
    pub fn frame(&mut self, traces: Option<&Traces>, dt: f32, now: f64) {
        let s = &self.s;
        let keep = self.keep(dt);
        let vec_tau = s.vector_persistence / 1000.0;
        let moving = self.saver.as_ref().is_some_and(|sv| sv.moving);
        let keep_mq = (-dt * 1000.0 / if moving { MOVING_PERSIST } else { MARQUEE_PERSIST }).exp();
        let (fw, fh) = (self.w as f32, self.h as f32);
        unsafe {
            let gl = &self.gl;
            // Phosphor: fade what's there, then add this sweep's light.
            gl.enable(glow::BLEND);
            gl.blend_func(glow::ZERO, glow::SRC_ALPHA);
            gl.use_program(Some(self.p_decay));
            u1f(gl, self.p_decay, "keep", keep);
            u1f(gl, self.p_decay, "keepVec", (-dt / vec_tau).exp());
            u1f(gl, self.p_decay, "keepFast", keep_mq);
            let fast = if moving { self.vec_rect } else if self.mq.is_some() { self.mq_rect } else { [0.0; 4] };
            u4f(gl, self.p_decay, "fastRect", fast);
            self.pass(self.p_decay, Some(&self.phos));

            gl.blend_func(glow::ONE, glow::ONE);
            if let Some(traces) = traces {
                let n = traces.tubes[0].len().min(traces.tubes[1].len()).min(MAX_POINTS);
                let data: Vec<u8> = traces.tubes.iter().flat_map(|t| &t[..n]).flatten().flat_map(|f| f.to_ne_bytes()).collect();
                self.bind(0, self.traces);
                gl.tex_sub_image_2d(
                    glow::TEXTURE_2D, 0, 0, 0, n as i32, 1, glow::RG, glow::FLOAT,
                    glow::PixelUnpackData::Slice(Some(&data[..n * 8])),
                );
                gl.tex_sub_image_2d(
                    glow::TEXTURE_2D, 0, 0, 1, n as i32, 1, glow::RG, glow::FLOAT,
                    glow::PixelUnpackData::Slice(Some(&data[n * 8..])),
                );
                gl.bind_vertex_array(Some(self.empty));
                gl.use_program(Some(self.p_beam));
                u1f(gl, self.p_beam, "energy", traces.energy);
                u1f(gl, self.p_beam, "clipEdge", 0.0);
                if n > 1 {
                    gl.draw_arrays_instanced(glow::TRIANGLES, 0, 6 * (n as i32 - 1), 2);
                }

            }

            // Vector display: the beam advances along the path, redrawing it once per period.
            // A stroke peaks at `intensity` when redrawn and has faded to exp(-T/tau) by the next pass.
            gl.use_program(Some(self.p_vec));
            u1i(gl, self.p_vec, "effect", self.idle.0);
            u1f(gl, self.p_vec, "progress", self.idle.1);
            u2f(gl, self.p_vec, "center", [self.vec_origin[0] + self.vec_box / 2.0, self.vec_origin[1] + self.vec_box / 2.0]);
            u1f(gl, self.p_vec, "box", self.vec_box);
            let dark = self.idle.1 >= 1.0 || self.saver.is_some();
            if let Some(sv) = &mut self.saver {
                let count = sv.count as f32;
                let (start, end) = if sv.moving {
                    // all of it every frame, once sketched in
                    sv.head = (sv.head + count * dt / sv.period).min(count);
                    (0, sv.head as i32)
                } else {
                    let start = sv.head as i32;
                    sv.head += count * dt / sv.period;
                    let end = sv.head as i32;
                    if sv.head >= count {
                        sv.head -= count;
                        sv.period = s.vector_refresh / 1000.0;
                    }
                    (start, end)
                };
                if end > start && sv.effect.1 < 1.0 {
                    let refresh = s.vector_refresh / 1000.0;
                    let (count, spacing, effect, moving, center) = (sv.count, sv.spacing, sv.effect, sv.moving, sv.center);
                    self.bind(0, self.saver_tex);
                    gl.use_program(Some(self.p_vec));
                    u1i(gl, self.p_vec, "effect", effect.0);
                    u1f(gl, self.p_vec, "progress", effect.1);
                    u2f(gl, self.p_vec, "center", [self.vec_origin[0] + center[0], self.vec_origin[1] + center[1]]);
                    u1i(gl, self.p_vec, "count", count as i32);
                    u2f(gl, self.p_vec, "origin", self.vec_origin);
                    u2f(gl, self.p_vec, "shift", [0.0, 0.0]);
                    u4f(gl, self.p_vec, "clip", self.vec_rect); // keep flying debris on this tube
                    u1f(gl, self.p_vec, "clipEdge", 2.0);
                    u1f(gl, self.p_vec, "sigma", s.vector_beam);
                    let fresh = if moving { 1.0 - keep_mq } else { 1.0 - (-refresh / vec_tau).exp() };
                    u1f(gl, self.p_vec, "energy", s.vector_intensity * spacing * fresh);
                    let end = if moving { end.min(count as i32 - 1) } else { end };
                    gl.draw_arrays(glow::TRIANGLES, 6 * start, 6 * (end - start));
                }
            }
            u2f(gl, self.p_vec, "center", [self.vec_origin[0] + self.vec_box / 2.0, self.vec_origin[1] + self.vec_box / 2.0]);
            if let Some(p) = &self.points {
                if now >= self.vec_start && !dark {
                    let count = p.count as f32;
                    let start = self.vec_head as i32;
                    self.vec_head += count * dt / self.vec_period;
                    let end = self.vec_head as i32;
                    if self.vec_head >= count {
                        self.vec_head -= count;
                        self.vec_period = s.vector_refresh / 1000.0;
                    }
                    if end > start {
                        self.bind(0, p.tex);
                        gl.use_program(Some(self.p_vec));
                        let refresh = s.vector_refresh / 1000.0;
                        u1i(gl, self.p_vec, "count", p.count as i32);
                        u2f(gl, self.p_vec, "origin", self.vec_origin);
                        u2f(gl, self.p_vec, "shift", [0.0, 0.0]);
                        u4f(gl, self.p_vec, "clip", self.vec_rect); // keep flying debris on this tube
                        u1f(gl, self.p_vec, "clipEdge", 2.0);
                        u1f(gl, self.p_vec, "sigma", s.vector_beam);
                        u1f(gl, self.p_vec, "energy", s.vector_intensity * p.spacing * (1.0 - (-refresh / vec_tau).exp()));
                        gl.draw_arrays(glow::TRIANGLES, 6 * start, 6 * (end - start));
                    }
                }
            }

            // Scrolling title: redrawn whole every frame (two copies, one loop apart) so it
            // moves smoothly; it fades in as the cover fades out.
            if let Some(mq) = &self.mq {
                if now >= self.vec_start && !dark {
                    let [x, y, _, _] = self.mq_rect;
                    self.bind(0, mq.points.tex);
                    gl.use_program(Some(self.p_vec));
                    u1i(gl, self.p_vec, "count", mq.points.count as i32);
                    u2f(gl, self.p_vec, "origin", [x - self.marquee_scroll(now), y]);
                    u2f(gl, self.p_vec, "shift", [mq.loop_w, 0.0]);
                    u4f(gl, self.p_vec, "clip", self.mq_rect);
                    u1f(gl, self.p_vec, "clipEdge", MARQUEE_EDGE);
                    let energy = s.vector_intensity * mq.points.spacing * (1.0 - keep_mq) * (1.0 - self.art_alpha(now));
                    u1f(gl, self.p_vec, "energy", energy);
                    gl.draw_arrays_instanced(glow::TRIANGLES, 0, 6 * (mq.points.count as i32 - 1), 2);
                }
            }
            gl.disable(glow::BLEND);

            // Bloom: 1/4 and 1/8 resolution, each blurred separably.
            let blur = |src: &Target, dst: &Target, dir: [f32; 2]| {
                self.bind(0, src.tex);
                gl.use_program(Some(self.p_blur));
                u2f(gl, self.p_blur, "dir", dir);
                self.pass(self.p_blur, Some(dst));
            };
            let down = |src: &Target, dst: &Target, texel: [f32; 2]| {
                self.bind(0, src.tex);
                gl.use_program(Some(self.p_down));
                u2f(gl, self.p_down, "texel", texel);
                self.pass(self.p_down, Some(dst));
            };
            down(&self.phos, &self.b4[0], [1.0 / fw, 1.0 / fh]);
            blur(&self.b4[0], &self.b4[1], [4.0 / fw, 0.0]);
            blur(&self.b4[1], &self.b4[0], [0.0, 4.0 / fh]);
            down(&self.b4[0], &self.b8[0], [2.0 / fw, 2.0 / fh]);
            blur(&self.b8[0], &self.b8[1], [8.0 / fw, 0.0]);
            blur(&self.b8[1], &self.b8[0], [0.0, 8.0 / fh]);

            // Composite to the screen.
            self.bind(0, self.phos.tex);
            self.bind(1, self.b4[0].tex);
            self.bind(2, self.b8[0].tex);
            self.bind(3, self.overlays[self.mode]);
            self.bind(4, self.art.unwrap_or(self.blank));
            self.bind(5, self.mq.as_ref().map_or(self.blank, |m| m.tex));
            gl.use_program(Some(self.p_comp));
            u1f(gl, self.p_comp, "time", (now % 1000.0) as f32);
            u4f(gl, self.p_comp, "artFit", self.art_fit);
            u1f(gl, self.p_comp, "artAlpha", self.art_alpha(now));
            u4f(gl, self.p_comp, "mqRect", self.mq_rect);
            u1f(gl, self.p_comp, "mqLoop", self.mq.as_ref().map_or(0.0, |m| m.loop_w));
            u1f(gl, self.p_comp, "mqScroll", if self.mq.is_some() { self.marquee_scroll(now) } else { 0.0 });
            self.pass(self.p_comp, None);
        }
    }

    /// The frame just drawn (as composed; the display may rotate it, see display.rs).
    pub fn screenshot(&self) -> RgbaImage {
        let (w, h) = (self.w as u32, self.h as u32);
        let mut buf = vec![0u8; (w * h * 4) as usize];
        unsafe {
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            self.gl.read_pixels(0, 0, w as i32, h as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut buf)));
        }
        image::imageops::flip_vertical(&RgbaImage::from_raw(w, h, buf).unwrap()) // GL reads bottom row first
    }
}
