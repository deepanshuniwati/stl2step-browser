//! WebGPU preview and preflight for STL2STEP Browser.
//!
//! This crate is deliberately separate from `mesh-mix-engine`: the
//! conversion worker stays free of a graphics stack, and a browser without
//! WebGPU can still convert. The preview renderer and the compute kernel run
//! only on the page's main thread.

use std::borrow::Cow;

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{JsFuture, future_to_promise};
use web_sys::HtmlCanvasElement;
use wgpu::util::DeviceExt;

const SHADER: &str = r#"
struct Camera {
    mvp: mat4x4<f32>,
    eye: vec4<f32>,
    light: vec4<f32>,
};

@group(0) @binding(0) var<uniform> camera: Camera;

struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
};

@vertex
fn vs_main(@location(0) position: vec3<f32>) -> VertexOut {
    var out: VertexOut;
    out.world = position;
    out.clip = camera.mvp * vec4<f32>(position, 1.0);
    return out;
}

@fragment
fn fs_main(in: VertexOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let n0 = normalize(cross(dpdx(in.world), dpdy(in.world)));
    let n = select(-n0, n0, front);
    let light_dir = normalize(camera.light.xyz);
    let diffuse = max(dot(n, light_dir), 0.0);
    let view_dir = normalize(camera.eye.xyz - in.world);
    let rim = pow(1.0 - max(dot(n, view_dir), 0.0), 2.0);
    let fill = max(dot(n, normalize(vec3<f32>(-0.55, -0.15, 0.30))), 0.0);
    let color = vec3<f32>(0.18, 0.56, 0.45) * (0.20 + 0.65 * diffuse + 0.15 * fill)
        + vec3<f32>(0.08, 0.24, 0.20) * rim;
    return vec4<f32>(color, 1.0);
}
"#;

const COMPUTE: &str = r#"
@group(0) @binding(0) var<storage, read> positions: array<vec4<f32>>;
@group(0) @binding(1) var<storage, read_write> stats: array<vec4<f32>>;
@group(0) @binding(2) var<uniform> parameters: vec4<f32>;
var<workgroup> partial: array<vec4<f32>, 64>;

@compute @workgroup_size(64)
fn cs_main(@builtin(global_invocation_id) id: vec3<u32>,
           @builtin(local_invocation_index) lane: u32,
           @builtin(workgroup_id) group: vec3<u32>) {
    let triangle = id.x;
    var value = vec4<f32>(0.0);
    if (triangle < arrayLength(&positions) / 3u) {
        let a = positions[triangle * 3u].xyz;
        let b = positions[triangle * 3u + 1u].xyz;
        let c = positions[triangle * 3u + 2u].xyz;
        let area = length(cross(b - a, c - a)) * 0.5;
        value = vec4<f32>(area, dot(a, cross(b, c)) / 6.0,
                          select(0.0, 1.0, area <= parameters.x), 0.0);
    }
    partial[lane] = value;
    workgroupBarrier();
    for (var stride = 32u; stride > 0u; stride >>= 1u) {
        if (lane < stride) {
            partial[lane] += partial[lane + stride];
        }
        workgroupBarrier();
    }
    if (lane == 0u) {
        stats[group.x] = partial[0];
    }
}
"#;

#[derive(Clone, Copy)]
struct SphereHint {
    center: [f64; 3],
    radius: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct CameraUniform {
    mvp: [[f32; 4]; 4],
    eye: [f32; 4],
    light: [f32; 4],
}

#[wasm_bindgen]
pub struct GpuPreview {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    canvas: HtmlCanvasElement,
    pipeline: wgpu::RenderPipeline,
    compute_pipeline: wgpu::ComputePipeline,
    compute_bind_layout: wgpu::BindGroupLayout,
    camera_buffer: wgpu::Buffer,
    camera_bind: wgpu::BindGroup,
    depth_view: wgpu::TextureView,
    vertex_buffer: Option<wgpu::Buffer>,
    triangle_count: u32,
    vertex_count: u32,
    center: Vec3,
    radius: f32,
    bounds: [f32; 6],
    sphere: Option<SphereHint>,
    yaw: f32,
    pitch: f32,
    zoom: f32,
    adapter: String,
}

fn js_error(message: impl AsRef<str>) -> JsValue {
    JsValue::from_str(message.as_ref())
}

fn canvas_size(canvas: &HtmlCanvasElement) -> (u32, u32) {
    let width = canvas.client_width().max(1) as u32;
    let height = canvas.client_height().max(1) as u32;
    (width.max(1), height.max(1))
}

fn stl_vertices(bytes: &[u8]) -> Result<Vec<[f32; 4]>, String> {
    if bytes.len() >= 84 {
        let count = u32::from_le_bytes(bytes[80..84].try_into().unwrap()) as usize;
        if count > 0 && 84usize.saturating_add(count.saturating_mul(50)) <= bytes.len() {
            let mut vertices = Vec::with_capacity(count * 3);
            for triangle in 0..count {
                let base = 84 + triangle * 50 + 12;
                for vertex in 0..3 {
                    let at = base + vertex * 12;
                    let point = [
                        f32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()),
                        f32::from_le_bytes(bytes[at + 4..at + 8].try_into().unwrap()),
                        f32::from_le_bytes(bytes[at + 8..at + 12].try_into().unwrap()),
                    ];
                    vertices.push([point[0], point[1], point[2], 1.0]);
                }
            }
            return Ok(vertices);
        }
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "not ASCII or binary STL")?;
    let mut values = Vec::new();
    for line in text.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        if words.first() == Some(&"vertex") && words.len() >= 4 {
            let point: Vec<f32> = words[1..4]
                .iter()
                .filter_map(|word| word.parse().ok())
                .collect();
            if point.len() == 3 {
                values.push([point[0], point[1], point[2], 1.0]);
            }
        }
    }
    if values.is_empty() || values.len() % 3 != 0 {
        return Err("no triangles found in STL".into());
    }
    Ok(values)
}

fn bounds(vertices: &[[f32; 4]]) -> ([f32; 6], Vec3, f32) {
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    for vertex in vertices {
        let point = Vec3::new(vertex[0], vertex[1], vertex[2]);
        lo = lo.min(point);
        hi = hi.max(point);
    }
    let center = (lo + hi) * 0.5;
    let radius = ((hi - lo).length() * 0.5).max(1e-4);
    ([lo.x, lo.y, lo.z, hi.x, hi.y, hi.z], center, radius)
}

fn sphere_hint(vertices: &[[f32; 4]], center: Vec3, radius: f32) -> Option<SphereHint> {
    if vertices.len() < 12 || !radius.is_finite() || radius <= 0.0 {
        return None;
    }
    let tolerance = (radius as f64 * 1e-3).max(1e-6);
    for vertex in vertices {
        let point = Vec3::new(vertex[0], vertex[1], vertex[2]);
        if (point.distance(center) - radius).abs() as f64 > tolerance {
            return None;
        }
    }
    // A sphere has outward-facing triangles: the winding normal must point
    // away from the centre. Reject a sphere of inward or mixed winding; the
    // normal recognition path handles those.
    for triangle in vertices.chunks_exact(3) {
        let points = [
            Vec3::new(triangle[0][0], triangle[0][1], triangle[0][2]),
            Vec3::new(triangle[1][0], triangle[1][1], triangle[1][2]),
            Vec3::new(triangle[2][0], triangle[2][1], triangle[2][2]),
        ];
        let normal = (points[1] - points[0]).cross(points[2] - points[0]);
        if normal.length_squared() <= 1e-20 {
            continue;
        }
        let centroid = (points[0] + points[1] + points[2]) / 3.0;
        if normal.dot(centroid - center) <= 0.0 {
            return None;
        }
    }
    Some(SphereHint {
        center: [center.x as f64, center.y as f64, center.z as f64],
        radius: radius as f64,
    })
}

impl GpuPreview {
    fn create_depth(&self, width: u32, height: u32) -> wgpu::TextureView {
        self.device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("mesh preview depth"),
                size: wgpu::Extent3d {
                    width: width.max(1),
                    height: height.max(1),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Depth32Float,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor::default())
    }

    fn camera(&self) -> CameraUniform {
        let distance = self.radius * 2.7 * self.zoom;
        let eye = self.center
            + Vec3::new(
                distance * self.pitch.cos() * self.yaw.sin(),
                distance * self.pitch.sin(),
                distance * self.pitch.cos() * self.yaw.cos(),
            );
        let view = Mat4::look_at_rh(eye, self.center, Vec3::Y);
        let aspect = self.config.width as f32 / self.config.height.max(1) as f32;
        let projection = Mat4::perspective_rh(
            45f32.to_radians(),
            aspect,
            self.radius * 0.001,
            self.radius * 40.0,
        );
        let mvp = projection * view;
        CameraUniform {
            mvp: mvp.to_cols_array_2d(),
            eye: [eye.x, eye.y, eye.z, 1.0],
            light: [0.4, 0.8, 0.5, 0.0],
        }
    }

    fn frame(&mut self) -> Result<(), JsValue> {
        if self.vertex_buffer.is_none() || self.vertex_count == 0 {
            return Ok(());
        }
        let camera = self.camera();
        self.queue
            .write_buffer(&self.camera_buffer, 0, bytemuck::bytes_of(&camera));

        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => frame,
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                self.surface.configure(&self.device, &self.config);
                frame
            }
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.device, &self.config);
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                return Err(js_error("WebGPU surface validation failed"));
            }
        };
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("mesh preview"),
            });
        {
            let color = wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: 0.027,
                        g: 0.075,
                        b: 0.067,
                        a: 1.0,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            };
            let depth = wgpu::RenderPassDepthStencilAttachment {
                view: &self.depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("mesh preview pass"),
                color_attachments: &[Some(color)],
                depth_stencil_attachment: Some(depth),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.camera_bind, &[]);
            if let Some(buffer) = &self.vertex_buffer {
                pass.set_vertex_buffer(0, buffer.slice(..));
                pass.draw(0..self.vertex_count, 0..1);
            }
        }
        self.queue.submit(Some(encoder.finish()));
        self.queue.present(frame);
        Ok(())
    }
}

#[wasm_bindgen]
pub async fn create_preview(canvas: HtmlCanvasElement) -> Result<GpuPreview, JsValue> {
    let mut instance_descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    instance_descriptor.backends = wgpu::Backends::BROWSER_WEBGPU;
    let instance = wgpu::Instance::new(instance_descriptor);
    let surface = instance
        .create_surface(wgpu::SurfaceTarget::Canvas(canvas.clone()))
        .map_err(|error| js_error(format!("WebGPU surface: {error}")))?;
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::None,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        })
        .await
        .map_err(|error| js_error(format!("WebGPU adapter: {error}")))?;
    let (device, queue) = adapter
        .request_device(&wgpu::DeviceDescriptor {
            label: Some("STL2STEP Browser GPU preview"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
            ..Default::default()
        })
        .await
        .map_err(|error| js_error(format!("WebGPU device: {error}")))?;

    let size = canvas_size(&canvas);
    canvas.set_width(size.0);
    canvas.set_height(size.1);
    let config = surface
        .get_default_config(&adapter, size.0, size.1)
        .ok_or_else(|| js_error("WebGPU surface has no supported configuration"))?;
    surface.configure(&device, &config);

    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("mesh preview shader"),
        source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(SHADER)),
    });
    let compute_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("mesh preflight shader"),
        source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(COMPUTE)),
    });
    let camera_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("camera layout"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    });
    let compute_bind_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("preflight layout"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: false },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
        ],
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("mesh preview layout"),
        bind_group_layouts: &[Some(&camera_layout)],
        immediate_size: 0,
    });
    let compute_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("mesh preflight layout"),
        bind_group_layouts: &[Some(&compute_bind_layout)],
        immediate_size: 0,
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("mesh preview pipeline"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: 16,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &[wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x3,
                    offset: 0,
                    shader_location: 0,
                }],
            })],
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: config.format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            strip_index_format: None,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: None,
            unclipped_depth: false,
            polygon_mode: wgpu::PolygonMode::Fill,
            conservative: false,
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    });
    let compute_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("mesh preflight pipeline"),
        layout: Some(&compute_layout),
        module: &compute_shader,
        entry_point: Some("cs_main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let camera_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("camera"),
        size: std::mem::size_of::<CameraUniform>() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let camera_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("camera bind"),
        layout: &camera_layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: camera_buffer.as_entire_binding(),
        }],
    });
    let depth_view = device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("depth"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        })
        .create_view(&wgpu::TextureViewDescriptor::default());

    let adapter_info = adapter.get_info();
    let adapter_name = if adapter_info.name.is_empty() {
        "browser GPU".to_string()
    } else {
        adapter_info.name
    };
    Ok(GpuPreview {
        surface,
        device,
        queue,
        config,
        canvas,
        pipeline,
        compute_pipeline,
        compute_bind_layout,
        camera_buffer,
        camera_bind,
        depth_view,
        vertex_buffer: None,
        triangle_count: 0,
        vertex_count: 0,
        center: Vec3::ZERO,
        radius: 1.0,
        bounds: [0.0; 6],
        sphere: None,
        yaw: 0.7,
        pitch: 0.38,
        zoom: 1.0,
        adapter: adapter_name,
    })
}

#[wasm_bindgen]
impl GpuPreview {
    #[wasm_bindgen(getter)]
    pub fn adapter(&self) -> String {
        self.adapter.clone()
    }

    #[wasm_bindgen(getter)]
    pub fn triangles(&self) -> u32 {
        self.triangle_count
    }

    pub fn upload_stl(&mut self, bytes: &[u8]) -> Result<String, JsValue> {
        let vertices = stl_vertices(bytes).map_err(js_error)?;
        let triangle_count = (vertices.len() / 3) as u32;
        if triangle_count == 0 {
            return Err(js_error("STL has no triangles"));
        }
        let byte_len = std::mem::size_of_val(vertices.as_slice());
        let max = self.device.limits().max_buffer_size;
        if byte_len as u64 > max {
            return Err(js_error(format!(
                "mesh needs {:.1} MB on the GPU, above this device's {:.1} MB buffer limit",
                byte_len as f64 / 1_000_000.0,
                max as f64 / 1_000_000.0
            )));
        }
        let (bounds, center, radius) = bounds(&vertices);
        let buffer = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("mesh vertices"),
                contents: bytemuck::cast_slice(&vertices),
                usage: wgpu::BufferUsages::VERTEX
                    | wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_DST,
            });
        self.vertex_buffer = Some(buffer);
        self.triangle_count = triangle_count;
        self.vertex_count = vertices.len() as u32;
        self.center = center;
        self.radius = radius;
        self.bounds = bounds;
        let sphere_radius = ((bounds[3] - bounds[0])
            .max(bounds[4] - bounds[1])
            .max(bounds[5] - bounds[2])
            * 0.5)
            .max(1e-4);
        self.sphere = sphere_hint(&vertices, center, sphere_radius);
        self.yaw = 0.7;
        self.pitch = 0.38;
        self.zoom = 1.0;
        self.frame()?;
        Ok(serde_json::json!({
            "triangles": triangle_count,
            "vertices": vertices.len(),
            "bounds": bounds,
            "hint": self.sphere.map(|sphere| serde_json::json!({
                "kind": "sphere",
                "center": sphere.center,
                "radius": sphere.radius,
            })),
            "adapter": self.adapter,
        })
        .to_string())
    }

    pub fn render(&mut self) -> Result<(), JsValue> {
        self.frame()
    }

    pub fn resize(&mut self, width: u32, height: u32) -> Result<(), JsValue> {
        let width = width.max(1);
        let height = height.max(1);
        if width == self.config.width && height == self.config.height {
            return Ok(());
        }
        self.canvas.set_width(width);
        self.canvas.set_height(height);
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
        self.depth_view = self.create_depth(width, height);
        self.frame()
    }

    pub fn orbit(&mut self, dx: f32, dy: f32, zoom: f32) -> Result<(), JsValue> {
        self.yaw -= dx * 0.008;
        self.pitch = (self.pitch + dy * 0.008).clamp(-1.5, 1.5);
        self.zoom = (self.zoom * (1.0 + zoom * 0.001)).clamp(0.15, 8.0);
        self.frame()
    }

    pub fn reset_view(&mut self) -> Result<(), JsValue> {
        self.yaw = 0.7;
        self.pitch = 0.38;
        self.zoom = 1.0;
        self.frame()
    }

    pub fn analyze(&self) -> Result<js_sys::Promise, JsValue> {
        let Some(buffer) = &self.vertex_buffer else {
            return Err(js_error("No mesh is loaded"));
        };
        let triangle_count = self.triangle_count;
        if triangle_count == 0 {
            return Err(js_error("No triangles to analyze"));
        }
        let workgroups = triangle_count.div_ceil(64);
        let limits = self.device.limits();
        if workgroups > limits.max_compute_workgroups_per_dimension
            || buffer.size() > u64::from(limits.max_storage_buffer_binding_size)
        {
            return Err(js_error("Mesh exceeds WebGPU compute limits"));
        }
        let output_size = u64::from(workgroups) * 16;
        let scale = (self.bounds[3] - self.bounds[0])
            .max(self.bounds[4] - self.bounds[1])
            .max(self.bounds[5] - self.bounds[2])
            .max(1e-6) as f64;
        let parameters = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("preflight parameters"),
                contents: bytemuck::cast_slice(&[(scale * scale * 1e-12) as f32, 0.0, 0.0, 0.0]),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let output = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("preflight stats"),
            size: output_size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("preflight readback"),
            size: output_size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("preflight bind"),
            layout: &self.compute_bind_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: output.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: parameters.as_entire_binding(),
                },
            ],
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("preflight"),
            });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("preflight pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.compute_pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.dispatch_workgroups(workgroups, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, output_size);
        self.queue.submit(Some(encoder.finish()));

        let slice = readback.slice(..);
        let promise = js_sys::Promise::new(&mut |resolve, reject| {
            let resolve = resolve.clone();
            let reject = reject.clone();
            slice.map_async(wgpu::MapMode::Read, move |result| match result {
                Ok(()) => {
                    let _ = resolve.call0(&JsValue::NULL);
                }
                Err(error) => {
                    let _ = reject.call1(&JsValue::NULL, &js_error(format!("{error}")));
                }
            });
        });
        let sphere = self.sphere;
        let adapter = self.adapter.clone();
        Ok(future_to_promise(async move {
            JsFuture::from(promise).await?;
            let data = readback
                .slice(..)
                .get_mapped_range()
                .map_err(|error| js_error(format!("{error}")))?;
            let stats: &[[f32; 4]] = bytemuck::cast_slice(&data);
            let mut area = 0.0f64;
            let mut volume = 0.0f64;
            let mut degenerate = 0usize;
            for &[triangle_area, triangle_volume, count, _] in stats {
                area += triangle_area as f64;
                volume += triangle_volume as f64;
                degenerate += count as usize;
            }
            drop(data);
            readback.unmap();
            Ok(JsValue::from_str(
                &serde_json::json!({
                    "triangles": triangle_count,
                    "area": area,
                    "volume": volume,
                    "degenerate": degenerate,
                    "readback_bytes": output_size,
                    "hint": if volume > 0.0 {
                        sphere.map(|sphere| serde_json::json!({
                            "kind": "sphere",
                            "center": sphere.center,
                            "radius": sphere.radius,
                        }))
                    } else {
                        None
                    },
                    "adapter": adapter,
                })
                .to_string(),
            ))
        }))
    }

    pub fn destroy(&mut self) {
        self.vertex_buffer = None;
    }
}
