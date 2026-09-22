/// mtt_cube — first MTT engine renderer milestone: one spinning cube.
///
/// Standalone wgpu window (no Python needed):
///   cargo run --manifest-path engine/native --bin mtt_cube
///
/// Deliberately simple: inline WGSL, rotation math in the shader (no matrix
/// library), backface culling off, depth test on. If this opens a window with
/// a coloured spinning cube, wgpu works on this machine and Phase 1 can wrap
/// it as an engine RendererProvider later.
use std::sync::Arc;
use std::time::Instant;

use wgpu::util::DeviceExt;
use winit::{
    dpi::PhysicalSize,
    event::*,
    event_loop::{ControlFlow, EventLoop},
    keyboard::{KeyCode, PhysicalKey},
    window::WindowBuilder,
};

// One vertex: position + flat colour (24 bytes, matches WGSL locations).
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

// 8 corners, one colour each (half-extent 1.0).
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

// Shader: fixed X tilt + Y spin from uniform.x, simple perspective divide.
// Uniform is a vec4 (16 bytes keeps WebGPU uniform alignment happy):
// x = spin angle (radians), y = aspect (width / height).
const CUBE_SHADER: &str = r#"
struct VsOut {
    @builtin(position) clip : vec4<f32>,
    @location(0) color : vec3<f32>,
};

@group(0) @binding(0) var<uniform> u : vec4<f32>;

@vertex
fn vs_main(@location(0) pos: vec3<f32>, @location(1) color: vec3<f32>) -> VsOut {
    let a = u.x;
    let c = cos(a);
    let s = sin(a);
    let t = 0.35; // fixed tilt so the spin reads in 3D
    let ct = cos(t);
    let st = sin(t);
    let p1 = vec3<f32>(pos.x, ct * pos.y - st * pos.z, st * pos.y + ct * pos.z);
    let p2 = vec3<f32>(c * p1.x + s * p1.z, p1.y, -s * p1.x + c * p1.z);
    let z = p2.z + 3.5; // camera distance (cube half-extent is 1.0)
    let f = 1.5 / max(z, 0.1); // cheap perspective
    var out : VsOut;
    out.clip = vec4<f32>(p2.x * f / max(u.y, 0.01), p2.y * f, (z - 1.0) * 0.2, 1.0);
    out.color = color;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    return vec4<f32>(in.color, 1.0);
}
"#;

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
    uniform_buf: wgpu::Buffer,
    uniform_group: wgpu::BindGroup,
    depth_view: wgpu::TextureView,
    angle: f32,
    last_frame: Instant,
}

impl State {
    // Set up instance -> adapter -> device -> pipeline (panics only here at
    // startup with a clear message; the frame loop itself never panics).
    fn new(window: Arc<winit::window::Window>) -> Self {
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
        // 16-byte uniform (angle, aspect, pad, pad).
        let uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mtt uniform"),
            contents: bytemuck::cast_slice(&[0.0f32, 1.0, 0.0, 0.0]),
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
                buffers: &[Vertex::layout()],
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
        let depth_view = Self::make_depth(&device, config.width, config.height);
        Self {
            window, surface, device, queue, config, size,
            pipeline, vertex_buf, index_buf, uniform_buf, uniform_group,
            depth_view, angle: 0.0, last_frame: Instant::now(),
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

    // Advance spin by real elapsed time and push angle+aspect to the GPU.
    fn update(&mut self) {
        let now = Instant::now();
        let dt = (now - self.last_frame).as_secs_f32();
        self.last_frame = now;
        self.angle = (self.angle + dt * 0.9) % (std::f32::consts::TAU);
        let aspect = self.config.width as f32 / self.config.height.max(1) as f32;
        self.queue.write_buffer(
            &self.uniform_buf,
            0,
            bytemuck::cast_slice(&[self.angle, aspect, 0.0, 0.0]),
        );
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
            pass.draw_indexed(0..INDICES.len() as u32, 0, 0..1);
        }
        self.queue.submit(std::iter::once(encoder.finish()));
        output.present();
        Ok(())
    }
}

fn main() {
    // Window + GPU setup (the only place that may exit with a message).
    let event_loop = EventLoop::new().expect("create event loop");
    let window = Arc::new(
        WindowBuilder::new()
            .with_title("Milk Toast Taco — cube")
            .with_inner_size(winit::dpi::LogicalSize::new(800.0, 600.0))
            .build(&event_loop)
            .expect("create window"),
    );
    let mut state = State::new(window.clone());
    println!("MTT cube running — close the window or press Esc to quit.");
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
