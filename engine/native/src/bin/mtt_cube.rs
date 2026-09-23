/// mtt_cube — MTT engine renderer: spinning demo cube + live ECS scene view.
///
/// Modes (no Python needed):
///   mtt_cube                       demo: one spinning cube (wgpu sanity check)
///   mtt_cube --scene scene.json    scene: one cube per entity, file reloaded ~2Hz
///   mtt_cube --check scene.json    headless: validate a scene file and exit
///   mtt_cube --help                usage
///
/// Scene format matches engine/mtt_engine/scene.py snapshots:
///   {"entities": [{"id": 1, "pos": [x, y, z], "vel": [...], "label": "..."}]}
/// MTT coords are z-up (see vehicle_physics.move_pos), so view maps
/// (x, y, z) -> (x, z, y). Positions are fit into a ~2-unit view volume.
/// Python side: engine/mtt_engine/render_wgpu.py (write/launch/follow/check).
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Instant, SystemTime};

use wgpu::util::DeviceExt;
use winit::{
    dpi::PhysicalSize,
    event::*,
    event_loop::{ControlFlow, EventLoop},
    keyboard::{KeyCode, PhysicalKey},
    window::WindowBuilder,
};

// Cap: 4096 instances x 32 bytes = 128 KB static buffer (no realloc on reload).
const MAX_INSTANCES: usize = 4096;
// How often the scene file mtime is polled in watch mode.
const RELOAD_INTERVAL_S: f32 = 0.5;

// One vertex: position + corner colour (24 bytes, WGSL locations 0-1).
#[repr(C)]
#[derive(Copy, Clone, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct Vertex {
    position: [f32; 3],
    color: [f32; 3],
}

impl Vertex {
    // Buffer layout shared with the shader (location 0 = pos, 1 = colour).
    fn layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Vertex>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 0,
                    format: wgpu::VertexFormat::Float32x3,
                },
                wgpu::VertexAttribute {
                    offset: 12,
                    shader_location: 1,
                    format: wgpu::VertexFormat::Float32x3,
                },
            ],
        }
    }
}

// One entity: view-space offset + colour/size (32 bytes, WGSL locations 2-3).
// Field order packs location 3 as (color.rgb, size): offset@0, pad@12,
// color@16, size@28.
#[repr(C)]
#[derive(Copy, Clone, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct Instance {
    offset: [f32; 3],
    _pad0: f32,
    color: [f32; 3],
    size: f32,
}

impl Instance {
    // Per-instance buffer layout (stepped once per cube, not per vertex).
    fn layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Instance>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 2,
                    format: wgpu::VertexFormat::Float32x3,
                },
                wgpu::VertexAttribute {
                    offset: 16,
                    shader_location: 3,
                    format: wgpu::VertexFormat::Float32x4,
                },
            ],
        }
    }
}

// 8 corners, one colour each (half-extent 1.0, scaled per instance).
const VERTICES: &[Vertex] = &[
    Vertex { position: [-1.0, -1.0, -1.0], color: [1.0, 0.2, 0.2] },
    Vertex { position: [1.0, -1.0, -1.0], color: [1.0, 0.6, 0.2] },
    Vertex { position: [1.0, 1.0, -1.0], color: [1.0, 1.0, 0.2] },
    Vertex { position: [-1.0, 1.0, -1.0], color: [0.2, 1.0, 0.2] },
    Vertex { position: [-1.0, -1.0, 1.0], color: [0.2, 0.2, 1.0] },
    Vertex { position: [1.0, -1.0, 1.0], color: [0.6, 0.2, 1.0] },
    Vertex { position: [1.0, 1.0, 1.0], color: [0.2, 1.0, 1.0] },
    Vertex { position: [-1.0, 1.0, 1.0], color: [1.0, 0.2, 0.6] },
];

// 12 triangles (winding irrelevant — culling is off, depth test decides).
const INDICES: &[u16] = &[
    4, 5, 6, 4, 6, 7, // front (+z)
    1, 0, 3, 1, 3, 2, // back (-z)
    0, 4, 7, 0, 7, 3, // left (-x)
    5, 1, 2, 5, 2, 6, // right (+x)
    3, 7, 6, 3, 6, 2, // top (+y)
    0, 1, 5, 0, 5, 4, // bottom (-y)
];

// Entity colours by id (8-entry palette, readable on the dark background).
const PALETTE: [[f32; 3]; 8] = [
    [0.2, 0.7, 1.0],
    [1.0, 0.5, 0.2],
    [0.3, 1.0, 0.4],
    [1.0, 0.3, 0.6],
    [1.0, 0.9, 0.2],
    [0.6, 0.4, 1.0],
    [0.2, 1.0, 0.9],
    [1.0, 1.0, 1.0],
];

// Shader: fixed X tilt + Y spin from uniform.x, simple perspective divide.
// Uniform vec4: x = spin angle (rad), y = aspect (w/h), z = demo tint
// (1 = vertex colours, 0 = instance colours).
const CUBE_SHADER: &str = r#"
struct VsOut {
    @builtin(position) clip : vec4<f32>,
    @location(0) color : vec3<f32>,
};

@group(0) @binding(0) var<uniform> u : vec4<f32>;

@vertex
fn vs_main(
    @location(0) pos: vec3<f32>,
    @location(1) vcolor: vec3<f32>,
    @location(2) off: vec3<f32>,
    @location(3) colsize: vec4<f32>,
) -> VsOut {
    let world = pos * colsize.a + off;
    let a = u.x;
    let c = cos(a);
    let s = sin(a);
    let t = 0.35; // fixed tilt so the spin reads in 3D
    let ct = cos(t);
    let st = sin(t);
    let p1 = vec3<f32>(world.x, ct * world.y - st * world.z, st * world.y + ct * world.z);
    let p2 = vec3<f32>(c * p1.x + s * p1.z, p1.y, -s * p1.x + c * p1.z);
    let z = p2.z + 3.5; // camera distance (view volume is ~2 units)
    let f = 1.5 / max(z, 0.1); // cheap perspective
    var out : VsOut;
    out.clip = vec4<f32>(p2.x * f / max(u.y, 0.01), p2.y * f, (z - 1.0) * 0.2, 1.0);
    out.color = mix(colsize.rgb, vcolor, u.z);
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    return vec4<f32>(in.color, 1.0);
}
"#;

// Scene file shape (matches scene.py snapshots; entities decoded leniently
// one by one so a single bad row can't kill the whole reload).
#[derive(serde::Deserialize, Default)]
struct SceneFile {
    #[serde(default)]
    entities: Vec<serde_json::Value>,
}

// Decode one entity row -> (MTT pos xyz, id). None = skip the row.
fn parse_entity(v: &serde_json::Value) -> Option<([f32; 3], i64)> {
    let id = v.get("id").and_then(|n| n.as_i64()).unwrap_or(0);
    let arr = v.get("pos")?.as_array()?;
    if arr.len() != 3 {
        return None;
    }
    let mut p = [0.0f32; 3];
    for (i, n) in arr.iter().enumerate() {
        let f = n.as_f64()? as f32;
        if !f.is_finite() {
            return None;
        }
        p[i] = f;
    }
    Some((p, id))
}

// Load + normalize a scene file -> render-ready instances.
// Returns (instances, raw_count, capped). Errors keep the previous scene:
// the caller logs and carries on with whatever is on screen.
fn load_scene(path: &std::path::Path) -> Result<(Vec<Instance>, usize, usize), String> {
    let text = fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let file: SceneFile =
        serde_json::from_str(&text).map_err(|e| format!("parse {}: {e}", path.display()))?;
    let mut raw: Vec<([f32; 3], i64)> = Vec::new();
    let mut skipped = 0;
    for v in &file.entities {
        match parse_entity(v) {
            Some(e) => raw.push(e),
            None => skipped += 1,
        }
    }
    if skipped > 0 {
        eprintln!("scene: skipped {skipped} bad entit{}", if skipped == 1 { "y" } else { "ies" });
    }
    let raw_count = raw.len();
    let shown = raw_count.min(MAX_INSTANCES);
    if raw_count == 0 {
        return Ok((Vec::new(), 0, 0));
    }
    // MTT is z-up: view maps (x, y, z) -> (x, z, y), then fit to ~2 units.
    let views: Vec<[f32; 3]> = raw.iter().map(|(p, _)| [p[0], p[2], p[1]]).collect();
    let mut min = views[0];
    let mut max = views[0];
    for v in &views[1..] {
        for i in 0..3 {
            min[i] = min[i].min(v[i]);
            max[i] = max[i].max(v[i]);
        }
    }
    let center = [
        (min[0] + max[0]) / 2.0,
        (min[1] + max[1]) / 2.0,
        (min[2] + max[2]) / 2.0,
    ];
    let half = (max[0] - min[0]).max(max[1] - min[1]).max(max[2] - min[2]) / 2.0;
    let scale = 1.2 / half.max(0.6);
    let size = if shown <= 64 { 0.16 } else if shown <= 512 { 0.10 } else { 0.06 };
    let list: Vec<Instance> = views[..shown]
        .iter()
        .zip(raw.iter())
        .map(|(v, (_, id))| Instance {
            offset: [
                (v[0] - center[0]) * scale,
                (v[1] - center[1]) * scale,
                (v[2] - center[2]) * scale,
            ],
            _pad0: 0.0,
            color: PALETTE[(id.rem_euclid(PALETTE.len() as i64)) as usize],
            size,
        })
        .collect();
    Ok((list, raw_count, shown))
}

// Renderer mode: demo cube, or a watched scene file.
enum Mode {
    Demo,
    Scene { path: PathBuf },
}

// All GPU state for the window (built once, resized on demand).
struct State {
    // Held to keep the window alive for the surface (never read directly).
    #[allow(dead_code)]
    window: Arc<winit::window::Window>,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    size: PhysicalSize<u32>,
    pipeline: wgpu::RenderPipeline,
    vertex_buf: wgpu::Buffer,
    index_buf: wgpu::Buffer,
    instance_buf: wgpu::Buffer,
    instance_count: u32,
    uniform_buf: wgpu::Buffer,
    uniform_group: wgpu::BindGroup,
    depth_view: wgpu::TextureView,
    mode: Mode,
    demo_tint: f32, // uniform.z: 1 = vertex colours (demo), 0 = instance colours
    last_check: Instant,
    last_mtime: Option<SystemTime>,
    titled_count: Option<usize>,
    angle: f32,
    last_frame: Instant,
}

impl State {
    // Set up instance -> adapter -> device -> pipeline (panics only here at
    // startup with a clear message; the frame loop itself never panics).
    fn new(window: Arc<winit::window::Window>, mode: Mode) -> Self {
        let size = window.inner_size();
        let instance = wgpu::Instance::default();
        let surface = instance.create_surface(window.clone()).expect("create surface");
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
        }))
        .expect("no suitable GPU adapter (try updating graphics drivers)");
        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("mtt device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
            },
            None,
        ))
        .expect("request device");
        let caps = surface.get_capabilities(&adapter);
        let format = caps.formats.iter().copied().find(|f| f.is_srgb()).unwrap_or(caps.formats[0]);
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: caps.present_modes[0],
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &config);

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mtt cube shader"),
            source: wgpu::ShaderSource::Wgsl(CUBE_SHADER.into()),
        });
        // 16-byte uniform (angle, aspect, demo_tint, pad).
        let uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mtt uniform"),
            contents: bytemuck::cast_slice(&[0.0f32, 1.0, 1.0, 0.0]),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let uniform_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mtt uniform layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let uniform_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mtt uniform group"),
            layout: &uniform_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform_buf.as_entire_binding() }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mtt pipeline layout"),
            bind_group_layouts: &[&uniform_layout],
            push_constant_ranges: &[],
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("mtt cube pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: "vs_main",
                buffers: &[Vertex::layout(), Instance::layout()],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: "fs_main",
                targets: &[Some(wgpu::ColorTargetState {
                    format: config.format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None, // off: winding can't hide the cube
                polygon_mode: wgpu::PolygonMode::Fill,
                unclipped_depth: false,
                conservative: false,
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth24Plus,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::Less,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: 1,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            multiview: None,
        });

        let vertex_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mtt cube verts"),
            contents: bytemuck::cast_slice(VERTICES),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let index_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mtt cube indices"),
            contents: bytemuck::cast_slice(INDICES),
            usage: wgpu::BufferUsages::INDEX,
        });
        // Static instance buffer (rewritten on scene reload, never resized).
        let instance_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mtt instances"),
            size: (MAX_INSTANCES * std::mem::size_of::<Instance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let depth_view = Self::make_depth(&device, config.width, config.height);
        let demo_tint = if matches!(mode, Mode::Demo) { 1.0 } else { 0.0 };
        let mut state = Self {
            window, surface, device, queue, config, size,
            pipeline, vertex_buf, index_buf, instance_buf, instance_count: 0,
            uniform_buf, uniform_group, depth_view, mode, demo_tint,
            last_check: Instant::now(), last_mtime: None, titled_count: None,
            angle: 0.0, last_frame: Instant::now(),
        };
        // First fill: demo cube, or the scene file if it's already there.
        match &state.mode {
            Mode::Demo => state.set_instances(vec![Instance {
                offset: [0.0, 0.0, 0.0],
                _pad0: 0.0,
                color: [1.0, 1.0, 1.0],
                size: 1.0,
            }]),
            Mode::Scene { .. } => state.reload_scene(true),
        }
        state
    }

    // Push an instance list to the GPU + refresh the title in scene mode.
    fn set_instances(&mut self, list: Vec<Instance>) {
        let n = list.len().min(MAX_INSTANCES);
        if n > 0 {
            self.queue.write_buffer(&self.instance_buf, 0, bytemuck::cast_slice(&list[..n]));
        }
        self.instance_count = n as u32;
        if let Mode::Scene { path } = &self.mode {
            if self.titled_count != Some(n) {
                self.titled_count = Some(n);
                self.window.set_title(&format!(
                    "MTT scene — {n} entit{} | {}",
                    if n == 1 { "y" } else { "ies" },
                    path.display()
                ));
            }
        }
    }

    // (Re)load the scene file. First load warns when missing (Python may not
    // have written it yet); later failures keep the last good scene on screen.
    fn reload_scene(&mut self, first: bool) {
        let path = match &self.mode {
            Mode::Scene { path } => path.clone(),
            Mode::Demo => return,
        };
        match load_scene(&path) {
            Ok((list, raw, shown)) => {
                if first {
                    println!("scene: {raw} entit{} ({shown} shown)", if raw == 1 { "y" } else { "ies" });
                }
                self.set_instances(list);
                self.last_mtime = fs::metadata(&path).and_then(|m| m.modified()).ok();
            }
            Err(e) => {
                if first {
                    eprintln!("scene: {e} (waiting for a valid file...)");
                } else {
                    eprintln!("scene reload failed, keeping last good scene: {e}");
                }
            }
        }
    }

    // Depth buffer matching the surface size (rebuilt on resize).
    fn make_depth(device: &wgpu::Device, w: u32, h: u32) -> wgpu::TextureView {
        device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("mtt depth"),
                size: wgpu::Extent3d { width: w.max(1), height: h.max(1), depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Depth24Plus,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor::default())
    }

    // Window resize: reconfigure surface + depth (guard against zero size).
    fn resize(&mut self, size: PhysicalSize<u32>) {
        if size.width > 0 && size.height > 0 {
            self.size = size;
            self.config.width = size.width;
            self.config.height = size.height;
            self.surface.configure(&self.device, &self.config);
            self.depth_view = Self::make_depth(&self.device, size.width, size.height);
        }
    }

    // Advance spin by real elapsed time, push angle+aspect+tint, poll the
    // scene file mtime in watch mode (~2 Hz).
    fn update(&mut self) {
        let now = Instant::now();
        let dt = (now - self.last_frame).as_secs_f32();
        self.last_frame = now;
        self.angle = (self.angle + dt * 0.9) % (std::f32::consts::TAU);
        let aspect = self.config.width as f32 / self.config.height.max(1) as f32;
        self.queue.write_buffer(
            &self.uniform_buf,
            0,
            bytemuck::cast_slice(&[self.angle, aspect, self.demo_tint, 0.0]),
        );
        if matches!(self.mode, Mode::Scene { .. })
            && now.duration_since(self.last_check).as_secs_f32() >= RELOAD_INTERVAL_S
        {
            self.last_check = now;
            let path = match &self.mode {
                Mode::Scene { path } => path.clone(),
                Mode::Demo => return,
            };
            let mtime = fs::metadata(&path).and_then(|m| m.modified()).ok();
            if mtime != self.last_mtime {
                self.reload_scene(false);
            }
        }
    }

    // Draw one frame (surface loss is reported out for the event loop).
    fn render(&mut self) -> Result<(), wgpu::SurfaceError> {
        let output = self.surface.get_current_texture()?;
        let view = output.texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("mtt encoder"),
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("mtt pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.05,
                            g: 0.06,
                            b: 0.09,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                occlusion_query_set: None,
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.uniform_group, &[]);
            pass.set_vertex_buffer(0, self.vertex_buf.slice(..));
            pass.set_index_buffer(self.index_buf.slice(..), wgpu::IndexFormat::Uint16);
            pass.set_vertex_buffer(1, self.instance_buf.slice(..));
            pass.draw_indexed(0..INDICES.len() as u32, 0, 0..self.instance_count);
        }
        self.queue.submit(std::iter::once(encoder.finish()));
        output.present();
        Ok(())
    }
}

const USAGE: &str = "\
Milk Toast Taco wgpu renderer
  mtt_cube                        demo: one spinning cube
  mtt_cube --scene scene.json     scene: one cube per entity (file watched, ~2Hz)
  mtt_cube --check scene.json     validate a scene file and exit (no window)
  mtt_cube --help                 this text
Scene format: {\"entities\": [{\"id\": 1, \"pos\": [x, y, z]}]} (z-up, meters)";

// Headless scene validation for --check (and pytest): prints a one-line
// summary, exit 0 on success, 1 on failure. No window is ever created.
fn check_scene(path: &std::path::Path) -> i32 {
    match load_scene(path) {
        Ok((_, raw, shown)) => {
            // BBox in MTT coords for the summary (re-read cheaply).
            let mut bbox = String::from("empty");
            if let Ok(text) = fs::read_to_string(path) {
                if let Ok(file) = serde_json::from_str::<SceneFile>(&text) {
                    let mut first = true;
                    let (mut lo, mut hi) = ([0.0f32; 3], [0.0f32; 3]);
                    for v in &file.entities {
                        if let Some((p, _)) = parse_entity(v) {
                            if first {
                                lo = p;
                                hi = p;
                                first = false;
                            } else {
                                for i in 0..3 {
                                    lo[i] = lo[i].min(p[i]);
                                    hi[i] = hi[i].max(p[i]);
                                }
                            }
                        }
                    }
                    if !first {
                        bbox = format!(
                            "bbox x[{:.1},{:.1}] y[{:.1},{:.1}] z[{:.1},{:.1}]",
                            lo[0], hi[0], lo[1], hi[1], lo[2], hi[2]
                        );
                    }
                }
            }
            println!("scene ok: {raw} entit{} ({shown} shown, cap {MAX_INSTANCES}), {bbox}",
                if raw == 1 { "y" } else { "ies" });
            0
        }
        Err(e) => {
            eprintln!("scene error: {e}");
            1
        }
    }
}

fn main() {
    // CLI first: --help/--check never touch the window (headless-safe).
    let mut scene_path: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1).peekable();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" => {
                println!("{USAGE}");
                return;
            }
            "--scene" => match args.next() {
                Some(p) => scene_path = Some(PathBuf::from(p)),
                None => {
                    eprintln!("--scene needs a file path\n{USAGE}");
                    std::process::exit(2);
                }
            },
            "--check" => match args.next() {
                Some(p) => std::process::exit(check_scene(PathBuf::from(p).as_path())),
                None => {
                    eprintln!("--check needs a file path\n{USAGE}");
                    std::process::exit(2);
                }
            },
            other => {
                eprintln!("unknown arg '{other}'\n{USAGE}");
                std::process::exit(2);
            }
        }
    }
    let mode = match scene_path {
        Some(path) => Mode::Scene { path },
        None => Mode::Demo,
    };
    let title = match &mode {
        Mode::Demo => "Milk Toast Taco — cube".to_string(),
        Mode::Scene { path } => format!("MTT scene — loading {} ...", path.display()),
    };
    // Window + GPU setup (the only place that may exit with a message).
    let event_loop = EventLoop::new().expect("create event loop");
    let window = Arc::new(
        WindowBuilder::new()
            .with_title(title)
            .with_inner_size(winit::dpi::LogicalSize::new(800.0, 600.0))
            .build(&event_loop)
            .expect("create window"),
    );
    let mut state = State::new(window.clone(), mode);
    match &state.mode {
        Mode::Demo => println!("MTT cube running — close the window or press Esc to quit."),
        Mode::Scene { .. } => println!("MTT scene running — edit the scene file, watch it update. Esc quits."),
    }
    event_loop.set_control_flow(ControlFlow::Poll); // spin continuously
    let _ = event_loop.run(move |event, elwt| match event {
        Event::WindowEvent { window_id, event } if window_id == window.id() => match event {
            WindowEvent::CloseRequested => elwt.exit(),
            WindowEvent::KeyboardInput {
                event: KeyEvent {
                    physical_key: PhysicalKey::Code(KeyCode::Escape),
                    state: ElementState::Pressed,
                    ..
                },
                ..
            } => elwt.exit(),
            WindowEvent::Resized(size) => state.resize(size),
            WindowEvent::RedrawRequested => {
                state.update();
                match state.render() {
                    Ok(()) => {}
                    // Lost surface (driver switch etc.): reconfigure and carry on.
                    Err(wgpu::SurfaceError::Lost) => state.resize(state.size),
                    Err(wgpu::SurfaceError::OutOfMemory) => elwt.exit(),
                    Err(e) => eprintln!("render error (retrying): {e:?}"),
                }
            }
            _ => {}
        },
        // No pending events: ask for the next frame (drives the animation).
        Event::AboutToWait => window.request_redraw(),
        _ => (),
    });
}
