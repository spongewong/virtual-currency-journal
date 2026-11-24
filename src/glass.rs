use eframe::{
    egui, egui_glow,
    glow::{self, HasContext},
};
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub struct Glass {
    tried: bool,
    gpu: Option<Gpu>,
}

impl Glass {
    pub fn backdrop(ctx: &egui::Context, id: egui::Id, glass: &Arc<Mutex<Self>>) {
        let state = glass.clone();
        let callback = egui_glow::CallbackFn::new(move |info, painter| {
            if let Ok(mut state) = state.lock() {
                state.paint(painter.gl(), info.screen_size_px, info.pixels_per_point);
            }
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
        // The GL context is current for this eframe paint callback.
        unsafe {
            if !self.tried {
                self.tried = true;
                self.gpu = Gpu::new(gl).ok();
            }
            let Some(gpu) = &mut self.gpu else {
                return;
            };
            let (width, height) = (width as i32, height as i32);
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(gpu.image));
            if gpu.size == (width, height) {
                gl.copy_tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, 0, 0, width, height);
            } else {
                gl.copy_tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8, 0, 0, width, height, 0);
                gpu.size = (width, height);
            }
            gl.disable(glow::BLEND);
            gl.use_program(Some(gpu.program));
            gl.bind_vertex_array(Some(gpu.vao));
            gl.uniform_1_i32(gpu.image_uniform.as_ref(), 0);
            gl.uniform_2_f32(
                gpu.step_uniform.as_ref(),
                2.8 * scale / width as f32,
                2.8 * scale / height as f32,
            );
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
            gl.bind_vertex_array(None);
            gl.bind_texture(glow::TEXTURE_2D, None);
        }
    }

    pub fn release(&mut self, gl: &glow::Context) {
        if let Some(gpu) = self.gpu.take() {
            unsafe {
                gl.delete_vertex_array(gpu.vao);
                gl.delete_texture(gpu.image);
                gl.delete_program(gpu.program);
            }
        }
    }
}

struct Gpu {
    program: glow::Program,
    vao: glow::VertexArray,
    image: glow::Texture,
    image_uniform: Option<glow::UniformLocation>,
    step_uniform: Option<glow::UniformLocation>,
    size: (i32, i32),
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
uniform vec2 pixel_step;
in vec2 uv;
out vec4 color;
void main() {
    float weights[5] = float[5](1.0, 4.0, 6.0, 4.0, 1.0);
    vec3 blur = vec3(0.0);
    for (int y = 0; y < 5; ++y)
        for (int x = 0; x < 5; ++x)
            blur += texture(scene, uv + vec2(float(x-2), float(y-2)) * pixel_step).rgb
                  * weights[x] * weights[y];
    color = vec4(blur / 256.0, 1.0);
}
"#;

impl Gpu {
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
        let image = gl.create_texture()?;
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, Some(image));
        for (param, value) in [
            (glow::TEXTURE_MIN_FILTER, glow::LINEAR),
            (glow::TEXTURE_MAG_FILTER, glow::LINEAR),
            (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
            (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
        ] {
            gl.tex_parameter_i32(glow::TEXTURE_2D, param, value as i32);
        }
        Ok(Self {
            program,
            vao,
            image,
            size: (0, 0),
            image_uniform: gl.get_uniform_location(program, "scene"),
            step_uniform: gl.get_uniform_location(program, "pixel_step"),
        })
    }
}
