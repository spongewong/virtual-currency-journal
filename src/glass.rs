use eframe::{
    egui, egui_glow,
    glow::{self, HasContext},
};
use std::sync::{Arc, Mutex};

const DOWNSAMPLE: i32 = 4;

#[derive(Default)]
pub struct Glass {
    tried: bool,
    gpu: Option<Gpu>,
}

impl Glass {
    pub fn backdrop(ctx: &egui::Context, id: egui::Id, glass: &Arc<Mutex<Self>>) {
        let state = glass.clone();
        let callback = egui_glow::CallbackFn::new(move |info, painter| {
            let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
            state.paint(painter.gl(), info.screen_size_px, info.pixels_per_point);
        });
        ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, id))
            .add(egui::epaint::PaintCallback {
                rect: ctx.screen_rect(),
                callback: Arc::new(callback),
            });
    }

    fn paint(&mut self, gl: &glow::Context, size: [u32; 2], scale: f32) {
        let [width, height] = size;
        if width == 0 || height == 0 {
            return;
        }
        unsafe {
            if !self.tried {
                self.tried = true;
                self.gpu = Gpu::new(gl).ok();
            }
            let Some(gpu) = &mut self.gpu else {
                return;
            };
            let (width, height) = (width as i32, height as i32);
            let (small_w, small_h) = ((width / DOWNSAMPLE).max(1), (height / DOWNSAMPLE).max(1));
            if gpu.small_size != (small_w, small_h) {
                gpu.resize(gl, small_w, small_h);
            }

            let blend_was_enabled = gl.is_enabled(glow::BLEND);
            let scissor_was_enabled = gl.is_enabled(glow::SCISSOR_TEST);
            gl.disable(glow::BLEND);
            gl.disable(glow::SCISSOR_TEST);

            // 1) Hardware bilinear downsample from default framebuffer into fbo_a (1/16 pixel count).
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, None);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(gpu.fbo_a));
            gl.blit_framebuffer(
                0,
                0,
                width,
                height,
                0,
                0,
                small_w,
                small_h,
                glow::COLOR_BUFFER_BIT,
                glow::LINEAR,
            );

            // 2) Separable 2-pass 5-tap Gaussian blur at 1/4 resolution (~40x fewer texture taps).
            gl.viewport(0, 0, small_w, small_h);
            gl.use_program(Some(gpu.program));
            gl.bind_vertex_array(Some(gpu.vao));
            gl.active_texture(glow::TEXTURE0);
            gl.uniform_1_i32(gpu.image_uniform.as_ref(), 0);

            let radius = 1.4 * scale.max(1.0);
            // Horizontal pass: tex_a -> fbo_b
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(gpu.fbo_b));
            gl.bind_texture(glow::TEXTURE_2D, Some(gpu.tex_a));
            gl.uniform_2_f32(gpu.step_uniform.as_ref(), radius / small_w as f32, 0.0);
            gl.draw_arrays(glow::TRIANGLES, 0, 3);

            // Vertical pass: tex_b -> fbo_a
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(gpu.fbo_a));
            gl.bind_texture(glow::TEXTURE_2D, Some(gpu.tex_b));
            gl.uniform_2_f32(gpu.step_uniform.as_ref(), 0.0, radius / small_h as f32);
            gl.draw_arrays(glow::TRIANGLES, 0, 3);

            // 3) Hardware bilinear upscale back onto default framebuffer.
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(gpu.fbo_a));
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, None);
            gl.blit_framebuffer(
                0,
                0,
                small_w,
                small_h,
                0,
                0,
                width,
                height,
                glow::COLOR_BUFFER_BIT,
                glow::LINEAR,
            );

            // Restore GL state cleanly for subsequent egui draws.
            gl.viewport(0, 0, width, height);
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            gl.bind_vertex_array(None);
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.use_program(None);
            if blend_was_enabled {
                gl.enable(glow::BLEND);
            }
            if scissor_was_enabled {
                gl.enable(glow::SCISSOR_TEST);
            }
        }
    }

    pub fn release(&mut self, gl: &glow::Context) {
        if let Some(gpu) = self.gpu.take() {
            unsafe {
                gl.delete_framebuffer(gpu.fbo_a);
                gl.delete_framebuffer(gpu.fbo_b);
                gl.delete_texture(gpu.tex_a);
                gl.delete_texture(gpu.tex_b);
                gl.delete_vertex_array(gpu.vao);
                gl.delete_program(gpu.program);
            }
        }
    }
}

struct Gpu {
    program: glow::Program,
    vao: glow::VertexArray,
    fbo_a: glow::Framebuffer,
    fbo_b: glow::Framebuffer,
    tex_a: glow::Texture,
    tex_b: glow::Texture,
    image_uniform: Option<glow::UniformLocation>,
    step_uniform: Option<glow::UniformLocation>,
    small_size: (i32, i32),
}

const VERTEX: &str = r#"
out vec2 uv;
void main() {
    vec2 p = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2));
    uv = p;
    gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
}
"#;

const FRAGMENT: &str = r#"
uniform sampler2D scene;
uniform vec2 step_dir;
in vec2 uv;
out vec4 color;
void main() {
    vec3 acc = texture(scene, uv).rgb * 0.375;
    acc += (texture(scene, uv + step_dir).rgb + texture(scene, uv - step_dir).rgb) * 0.25;
    acc += (texture(scene, uv + 2.0 * step_dir).rgb + texture(scene, uv - 2.0 * step_dir).rgb) * 0.0625;
    color = vec4(acc, 1.0);
}
"#;

impl Gpu {
    unsafe fn alloc_tex(gl: &glow::Context) -> Result<glow::Texture, String> {
        let tex = gl.create_texture()?;
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        for (param, value) in [
            (glow::TEXTURE_MIN_FILTER, glow::LINEAR),
            (glow::TEXTURE_MAG_FILTER, glow::LINEAR),
            (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
            (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
        ] {
            gl.tex_parameter_i32(glow::TEXTURE_2D, param, value as i32);
        }
        Ok(tex)
    }

    unsafe fn resize(&mut self, gl: &glow::Context, w: i32, h: i32) {
        gl.active_texture(glow::TEXTURE0);
        for (fbo, tex) in [(self.fbo_a, self.tex_a), (self.fbo_b, self.tex_b)] {
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA8 as i32,
                w,
                h,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(None),
            );
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(tex),
                0,
            );
        }
        gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        self.small_size = (w, h);
    }

    unsafe fn new(gl: &glow::Context) -> Result<Self, String> {
        let version = if gl.version().is_embedded {
            "#version 300 es\nprecision mediump float;\n"
        } else {
            "#version 150\n"
        };
        let program = gl.create_program()?;
        for (kind, body) in [
            (glow::VERTEX_SHADER, VERTEX),
            (glow::FRAGMENT_SHADER, FRAGMENT),
        ] {
            let shader = gl.create_shader(kind)?;
            gl.shader_source(shader, &format!("{version}{body}"));
            gl.compile_shader(shader);
            if !gl.get_shader_compile_status(shader) {
                let info = gl.get_shader_info_log(shader);
                gl.delete_shader(shader);
                gl.delete_program(program);
                return Err(info);
            }
            gl.attach_shader(program, shader);
            gl.delete_shader(shader);
        }
        gl.link_program(program);
        if !gl.get_program_link_status(program) {
            let info = gl.get_program_info_log(program);
            gl.delete_program(program);
            return Err(info);
        }
        let vao = gl.create_vertex_array()?;
        let tex_a = Self::alloc_tex(gl)?;
        let tex_b = Self::alloc_tex(gl)?;
        let fbo_a = gl.create_framebuffer()?;
        let fbo_b = gl.create_framebuffer()?;
        Ok(Self {
            program,
            vao,
            fbo_a,
            fbo_b,
            tex_a,
            tex_b,
            small_size: (0, 0),
            image_uniform: gl.get_uniform_location(program, "scene"),
            step_uniform: gl.get_uniform_location(program, "step_dir"),
        })
    }
}
