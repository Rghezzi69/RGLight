//! 3D view: the room's surfaces shaded by the calculated light, rendered with
//! wgpu into an off-screen image that egui shows in the central panel.
//!
//! Walls between the camera and the room are hidden automatically (a
//! "dollhouse" cut-away), so the inside is always visible from any angle.

use crate::app::{Layer, RGLightApp};
use crate::plan::{false_colour, legend};
use calc::radiosity::{RadiositySolution, Surface};
use calc::GridResult;
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Rgba, RichText, Sense, Vec2};
use eframe::egui_wgpu::{wgpu, RenderState};
use glam::{DVec2, DVec3, Mat4, Vec3};
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use wgpu::util::DeviceExt;

const MSAA: u32 = 4;
const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Shading {
    /// Illuminance in false colour, as on the plan.
    FalseColour,
    /// Grey levels from luminance (reflectance × illuminance / π), like a photo.
    Brightness,
}

pub struct View3d {
    yaw: f32,
    pitch: f32,
    /// Distance from the target, in multiples of the room's size.
    zoom: f32,
    pan: Vec3,
    pub shading: Shading,
    pub show_workplane: bool,
    /// Draw the CAD floor plan on the floor.
    pub show_underlay: bool,
    /// Buildings outside the room.
    pub show_buildings: bool,
    /// The other rooms of the floor plan around this one (electric light).
    pub whole_floor: bool,
    gpu: Option<Gpu>,
    /// Screen area of the 3D image in the last frame (for image export).
    last_rect: Rect,
    /// Outcome of the last image export, filled in when the screenshot arrives.
    export_status: Arc<Mutex<Option<(bool, String)>>>,
    /// True from the export request until its screenshot has been taken.
    exporting: Arc<AtomicBool>,
}

impl Default for View3d {
    fn default() -> Self {
        Self {
            yaw: -55f32.to_radians(),
            pitch: 35f32.to_radians(),
            zoom: 1.0,
            pan: Vec3::ZERO,
            shading: Shading::FalseColour,
            show_workplane: true,
            show_underlay: true,
            show_buildings: true,
            whole_floor: false,
            gpu: None,
            last_rect: Rect::NOTHING,
            export_status: Arc::default(),
            exporting: Arc::default(),
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Vertex {
    pos: [f32; 3],
    colour: [f32; 4],
    /// xyz: surface normal into the room; w = 1 hides it when seen from behind.
    normal: [f32; 4],
}

struct Gpu {
    pipeline: wgpu::RenderPipeline,
    uniforms: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    target: Option<Target>,
}

struct Target {
    size: [u32; 2],
    msaa: wgpu::TextureView,
    resolve: wgpu::TextureView,
    depth: wgpu::TextureView,
    id: egui::TextureId,
}

const SHADER: &str = r#"
struct Uniforms { view_proj: mat4x4<f32>, camera: vec4<f32> };
@group(0) @binding(0) var<uniform> u: Uniforms;

struct VIn {
    @location(0) pos: vec3<f32>,
    @location(1) colour: vec4<f32>,
    @location(2) normal: vec4<f32>,
};
struct VOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) colour: vec4<f32>,
    @location(1) world: vec3<f32>,
    @location(2) normal: vec4<f32>,
};

@vertex
fn vs_main(v: VIn) -> VOut {
    var o: VOut;
    o.clip = u.view_proj * vec4<f32>(v.pos, 1.0);
    o.colour = v.colour;
    o.world = v.pos;
    o.normal = v.normal;
    return o;
}

@fragment
fn fs_main(v: VOut) -> @location(0) vec4<f32> {
    // Room surfaces are seen from inside only: hide those facing away from the camera.
    if (v.normal.w > 0.5 && dot(v.normal.xyz, u.camera.xyz - v.world) < 0.0) {
        discard;
    }
    return v.colour;
}
"#;

impl Gpu {
    fn new(rs: &RenderState) -> Self {
        let device = &rs.device;
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("view3d"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("view3d uniforms"),
            size: 80,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("view3d"),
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
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("view3d"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniforms.as_entire_binding() }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("view3d"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let attributes = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x4, 2 => Float32x4];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("view3d"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Vertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &attributes,
                })],
            },
            primitive: wgpu::PrimitiveState { cull_mode: None, ..Default::default() },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState { count: MSAA, ..Default::default() },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: COLOR_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        Self { pipeline, uniforms, bind_group, target: None }
    }

    /// (Re)create the off-screen textures when the view changes size.
    fn ensure_target(&mut self, rs: &RenderState, size: [u32; 2]) -> egui::TextureId {
        if let Some(t) = &self.target
            && t.size == size
        {
            return t.id;
        }
        let device = &rs.device;
        let make = |label, format, samples, usage| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: samples,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        let msaa = make("view3d msaa", COLOR_FORMAT, MSAA, wgpu::TextureUsages::RENDER_ATTACHMENT);
        let resolve = make(
            "view3d colour",
            COLOR_FORMAT,
            1,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        let depth = make("view3d depth", DEPTH_FORMAT, MSAA, wgpu::TextureUsages::RENDER_ATTACHMENT);
        let mut renderer = rs.renderer.write();
        let id = match self.target.take() {
            Some(old) => {
                renderer.update_egui_texture_from_wgpu_texture(device, &resolve, wgpu::FilterMode::Linear, old.id);
                old.id
            }
            None => renderer.register_native_texture(device, &resolve, wgpu::FilterMode::Linear),
        };
        self.target = Some(Target { size, msaa, resolve, depth, id });
        id
    }

    fn render(&self, rs: &RenderState, view_proj: Mat4, camera: Vec3, vertices: &[Vertex], indices: &[u32]) {
        let Some(t) = &self.target else { return };
        let mut uniform = [0f32; 20];
        uniform[..16].copy_from_slice(&view_proj.to_cols_array());
        uniform[16..19].copy_from_slice(&camera.to_array());
        rs.queue.write_buffer(&self.uniforms, 0, as_bytes(&uniform));
        let device = &rs.device;
        let vbuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("view3d vertices"),
            contents: as_bytes(vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let ibuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("view3d indices"),
            contents: as_bytes(indices),
            usage: wgpu::BufferUsages::INDEX,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("view3d"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &t.msaa,
                    depth_slice: None,
                    resolve_target: Some(&t.resolve),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.035, g: 0.04, b: 0.05, a: 1.0 }),
                        store: wgpu::StoreOp::Discard,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &t.depth,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Discard }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if !indices.is_empty() {
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, &self.bind_group, &[]);
                pass.set_vertex_buffer(0, vbuf.slice(..));
                pass.set_index_buffer(ibuf.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..indices.len() as u32, 0, 0..1);
            }
        }
        rs.queue.submit([encoder.finish()]);
    }
}

fn as_bytes<T: Copy>(data: &[T]) -> &[u8] {
    // SAFETY: only used with padding-free `f32`/`u32` data and `Vertex` (repr(C), all f32).
    unsafe { std::slice::from_raw_parts(data.as_ptr().cast(), std::mem::size_of_val(data)) }
}

/// The scene as triangles, plus the value at the top of the colour scale.
struct Mesh {
    vertices: Vec<Vertex>,
    indices: Vec<u32>,
    scale_max: f64,
}

impl Mesh {
    fn quad(&mut self, corners: [Vec3; 4], colours: [Rgba; 4], normal: Vec3, room_surface: bool) {
        let base = self.vertices.len() as u32;
        let n = [normal.x, normal.y, normal.z, if room_surface { 1.0 } else { 0.0 }];
        for (p, c) in corners.into_iter().zip(colours) {
            self.vertices.push(Vertex { pos: p.to_array(), colour: c.to_array(), normal: n });
        }
        self.indices.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
    }

    /// A convex polygon as a triangle fan.
    fn polygon(&mut self, corners: &[Vec3], colours: &[Rgba], normal: Vec3, cull: bool) {
        let base = self.vertices.len() as u32;
        let n = [normal.x, normal.y, normal.z, if cull { 1.0 } else { 0.0 }];
        for (p, c) in corners.iter().zip(colours) {
            self.vertices.push(Vertex { pos: p.to_array(), colour: c.to_array(), normal: n });
        }
        for k in 1..corners.len().saturating_sub(1) as u32 {
            self.indices.extend([base, base + k, base + k + 1]);
        }
    }
}

/// Key for joining patch corners that coincide on one face (0.1 mm grid).
fn corner_key(face: usize, p: DVec3) -> (usize, i64, i64, i64) {
    let q = (p * 1e4).round();
    (face, q.x as i64, q.y as i64, q.z as i64)
}

/// Most floor-plan line segments drawn in 3D (the mesh is rebuilt every frame).
const MAX_PLAN_SEGMENTS: usize = 150_000;

fn v3(d: DVec3) -> Vec3 {
    d.as_vec3()
}

/// Mesh of the room coloured by the shown layer: maintained lx, daylight factor (%) or sunlight (lx).
fn build_mesh(app: &RGLightApp, sol: &RadiositySolution, view: &View3d, layer: Layer) -> Mesh {
    let mf = if layer == Layer::Electric { app.room.maintenance_factor } else { 1.0 };
    let is_opening = |s: Surface| matches!(s, Surface::Opening(_));
    let glass = Rgba::from_rgb(0.55, 0.74, 0.92);
    let door = Rgba::from_rgb(0.55, 0.38, 0.22);
    // Openings beyond the room's own lead into the next room (entered there).
    let is_door = |s: Surface| match s {
        Surface::Opening(k) => app.room.openings.get(k).is_none_or(|o| !o.lets_daylight_in()),
        _ => false,
    };
    let display_reflectance = |s: Surface| app.display_reflectance(s);

    // Maintained illuminance per patch, and per shared corner for smooth shading.
    let hours = app.sun_hours.as_ref().filter(|h| layer == Layer::SunHours && h.patches.len() == sol.patches.len());
    let emergency = app.emergency.as_ref().filter(|e| layer == Layer::Emergency && e.patches.len() == sol.patches.len());
    let lux: Vec<f64> = match (hours, year_patches(app, sol, layer)) {
        _ if emergency.is_some() => emergency.map_or_else(Vec::new, |e| e.patches.clone()),
        (Some(h), _) => h.patches.clone(),
        (None, Some(v)) => v.to_vec(),
        (None, None) => (0..sol.patches.len()).map(|k| sol.illuminance(k) * mf).collect(),
    };
    let mut corners: HashMap<(usize, i64, i64, i64), (f64, u32)> = HashMap::new();
    for (p, &e) in sol.patches.iter().zip(&lux) {
        for &c in &p.polygon {
            let entry = corners.entry(corner_key(p.face, c)).or_insert((0.0, 0));
            entry.0 += e;
            entry.1 += 1;
        }
    }
    let workplane = shown_grid(app, layer).filter(|_| view.show_workplane);
    // Colour scale: the 98th percentile of surface illuminance (by area), so a few
    // small hot spots, such as a wall right beside a luminaire, do not wash out the rest.
    let mut by_lux: Vec<(f64, f64)> =
        sol.patches.iter().zip(&lux).filter(|(p, _)| !is_opening(p.surface)).map(|(p, &e)| (e, p.area)).collect();
    for o in other_rooms(app, view, layer) {
        let s = &o.solution;
        by_lux.extend(
            s.patches.iter().enumerate().filter(|(_, p)| !is_opening(p.surface)).map(|(k, p)| (s.illuminance(k) * o.maintenance_factor, p.area)),
        );
    }
    by_lux.sort_by(|a, b| a.0.total_cmp(&b.0));
    let total_area: f64 = by_lux.iter().map(|x| x.1).sum();
    let mut acc = 0.0;
    let mut scale_max = by_lux.last().map_or(0.0, |x| x.0);
    for (e, a) in &by_lux {
        acc += a;
        if acc >= 0.98 * total_area {
            scale_max = *e;
            break;
        }
    }
    if let Some(r) = workplane {
        scale_max = scale_max.max(r.stats.max);
    }
    // Hours of sun: the scale runs to the hours the sun is up.
    if let Some(h) = hours {
        scale_max = h.day_hours;
    }
    let scale_max = scale_max.max(1e-9);

    // Exposure for the brightness view: average luminance maps to mid grey.
    let lum = |e: f64, rho: f64| rho * e / std::f64::consts::PI;
    let (mut lsum, mut asum) = (0.0, 0.0);
    for (p, &e) in sol.patches.iter().zip(&lux).filter(|(p, _)| !is_opening(p.surface)) {
        lsum += lum(e, display_reflectance(p.surface)) * p.area;
        asum += p.area;
    }
    let exposure = std::f64::consts::LN_2 / (lsum / asum.max(1e-9)).max(1e-9);
    let colour = |e: f64, rho: f64| -> Rgba {
        match view.shading {
            Shading::FalseColour => Rgba::from(false_colour(e / scale_max)),
            Shading::Brightness => {
                let g = (1.0 - (-lum(e, rho) * exposure).exp()) as f32;
                Rgba::from_rgb(g, g, g * 0.97)
            }
        }
    };

    let mut mesh = Mesh { vertices: Vec::new(), indices: Vec::new(), scale_max };
    for p in &sol.patches {
        let rho = display_reflectance(p.surface);
        let pts: Vec<Vec3> = p.polygon.iter().map(|&c| v3(c)).collect();
        let cols: Vec<Rgba> = p
            .polygon
            .iter()
            .map(|&c| {
                if is_opening(p.surface) {
                    return if is_door(p.surface) { door } else { glass };
                }
                let (s, n) = corners[&corner_key(p.face, c)];
                colour(s / n.max(1) as f64, rho)
            })
            .collect();
        // Every surface is hidden when seen from behind: room surfaces from
        // outside (the cut-away), furniture faces from inside the box.
        mesh.polygon(&pts, &cols, v3(p.normal), true);
    }
    // The other rooms of the floor, moved into this room's coordinates.
    for o in other_rooms(app, view, layer) {
        let s = &o.solution;
        let lux: Vec<f64> = (0..s.patches.len()).map(|k| s.illuminance(k) * o.maintenance_factor).collect();
        let mut corners: HashMap<(usize, i64, i64, i64), (f64, u32)> = HashMap::new();
        for (p, &e) in s.patches.iter().zip(&lux) {
            for &c in &p.polygon {
                let entry = corners.entry(corner_key(p.face, c)).or_insert((0.0, 0));
                entry.0 += e;
                entry.1 += 1;
            }
        }
        let shift = o.shift.extend(0.0);
        for p in &s.patches {
            let rho = o.display_reflectance(p);
            let pts: Vec<Vec3> = p.polygon.iter().map(|&c| v3(c + shift)).collect();
            let cols: Vec<Rgba> = p
                .polygon
                .iter()
                .map(|&c| {
                    if let Surface::Opening(k) = p.surface {
                        return if o.doors.get(k).copied().unwrap_or(false) { door } else { glass };
                    }
                    let (sum, n) = corners[&corner_key(p.face, c)];
                    colour(sum / n.max(1) as f64, rho)
                })
                .collect();
            mesh.polygon(&pts, &cols, v3(p.normal), true);
        }
        luminaire_boxes(&mut mesh, &o.luminaires, &o.ceiling, shift);
    }

    if let Some(r) = workplane {
        let g = app.layer_calc_grid(layer);
        let (du, dv) = (g.u / g.nu as f64, g.v / g.nv as f64);
        for j in 0..r.nv {
            for i in 0..r.nu {
                let e = r.at(i, j);
                if !e.is_finite() {
                    continue;
                }
                let c0 = g.origin + du * i as f64 + dv * j as f64;
                let corners = [c0, c0 + du, c0 + du + dv, c0 + dv].map(v3);
                mesh.quad(corners, [colour(e, 0.5); 4], Vec3::Z, false);
            }
        }
    }
    // Buildings outside: plain grey blocks, a little darker on the sides than on top. Like
    // the room's walls they are cut away when they stand between the camera and the room:
    // every face carries the direction from the building towards the room, so the shader
    // hides it when the camera is behind the building.
    if view.show_buildings {
        let (lo, hi) = crate::app::bounds(&app.outline);
        let room_centre = ((lo + hi) * 0.5).as_vec2();
        for o in &app.room.obstructions {
            let f = o.footprint();
            let h = o.height.max(0.0) as f32;
            let towards = (room_centre - glam::Vec2::new(o.x as f32, o.y as f32)).normalize_or_zero().extend(0.0);
            let (side, top) = (Rgba::from_rgb(0.42, 0.42, 0.46), Rgba::from_rgb(0.55, 0.55, 0.6));
            for k in 0..f.len() {
                let (a, b) = (f[k].as_vec2(), f[(k + 1) % f.len()].as_vec2());
                mesh.quad([a.extend(0.0), b.extend(0.0), b.extend(h), a.extend(h)], [side; 4], towards, true);
            }
            let t: Vec<Vec3> = f.iter().map(|p| p.as_vec2().extend(h)).collect();
            mesh.quad([t[0], t[1], t[2], t[3]], [top; 4], towards, true);
        }
    }
    // Overhangs and fins outside the windows, grey like buildings.
    let shade = Rgba::from_rgb(0.5, 0.5, 0.54);
    for o in &app.room.openings {
        for (q, towards) in o.shade_quads(&app.outline) {
            // Never cut away: they stand outside, so they are seen from outside the room.
            mesh.quad(q.map(|c| c.as_vec3()), [shade; 4], towards.as_vec2().extend(0.0), false);
        }
    }
    // The CAD floor plan as thin strips on the floor, out to twice the room's size around it.
    if view.show_underlay
        && let Some(u) = app.room.underlay.as_ref().filter(|u| u.show)
    {
        let (lo, hi) = crate::app::bounds(&app.outline);
        let size = (hi - lo).max_element().max(1.0);
        let view_box = (lo - DVec2::splat(size), hi + DVec2::splat(size));
        let half = (size * 0.0006) as f32;
        let line = Rgba::from_rgb(0.55, 0.55, 0.55);
        let z = 0.003f32;
        let mut budget = MAX_PLAN_SEGMENTS;
        'paths: for (closed, pts) in u.paths_in(view_box) {
            let n = pts.len();
            for k in 0..if closed { n } else { n - 1 } {
                if budget == 0 {
                    break 'paths;
                }
                budget -= 1;
                let (a, b) = (pts[k].as_vec2(), pts[(k + 1) % n].as_vec2());
                let d = (b - a).normalize_or_zero();
                if d == glam::Vec2::ZERO {
                    continue;
                }
                let side = glam::Vec2::new(-d.y, d.x) * half;
                let (a, b) = (a - d * half, b + d * half);
                let corners = [a - side, b - side, b + side, a + side].map(|p| p.extend(z));
                mesh.quad(corners, [line; 4], Vec3::Z, true);
            }
        }
    }
    let ceiling = crate::room::ceiling(&app.room, &app.outline);
    luminaire_boxes(&mut mesh, &app.luminaires, &ceiling, DVec3::ZERO);
    mesh
}

/// The other rooms of the floor to show: with the whole floor on, for electric light.
fn other_rooms<'a>(app: &'a RGLightApp, view: &View3d, layer: Layer) -> impl Iterator<Item = &'a crate::floor::OtherRoom> {
    app.floor.as_ref().filter(|_| view.whole_floor && layer == Layer::Electric).into_iter().flat_map(|f| f.others.iter())
}

/// Luminaires as small glowing boxes of their luminous size, correctly oriented, moved by `shift`.
fn luminaire_boxes(mesh: &mut Mesh, luminaires: &[calc::LuminaireInstance], ceiling: &calc::ceiling::Ceiling, shift: DVec3) {
    let glow = Rgba::from_rgb(1.0, 0.97, 0.85);
    for l in luminaires {
        let p = &l.photometry;
        let half = DVec3::new(
            p.luminous_length_m.max(0.12),
            p.luminous_width_m.max(0.12),
            p.luminous_height_m.max(0.03),
        ) * 0.5;
        let rot = l.orientation();
        // Keep a ceiling-mounted luminaire just below the ceiling so it is not hidden inside it:
        // its top face against the ceiling, along its own axis (square to a slope when mounted on one).
        let top = ceiling.at(l.position.truncate());
        let centre = if l.position.z > top - half.z {
            l.position.truncate().extend(top) + rot * DVec3::new(0.0, 0.0, -half.z)
        } else {
            l.position
        };
        let corner = |sx: f64, sy: f64, sz: f64| v3(centre + shift + rot * DVec3::new(sx * half.x, sy * half.y, sz * half.z));
        for (axis, sign) in [(0, 1.0), (0, -1.0), (1, 1.0), (1, -1.0), (2, 1.0), (2, -1.0)] {
            let mut pts = [[0.0f64; 3]; 4];
            for (k, (a, b)) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].into_iter().enumerate() {
                pts[k][axis] = sign;
                pts[k][(axis + 1) % 3] = a;
                pts[k][(axis + 2) % 3] = b;
            }
            let quad = pts.map(|q| corner(q[0], q[1], q[2]));
            let mut n = DVec3::ZERO;
            n[axis] = sign;
            mesh.quad(quad, [glow; 4], v3(rot * n), false);
        }
    }
}

pub fn view_3d(ui: &mut egui::Ui, app: &mut RGLightApp, frame: &eframe::Frame) {
    let has_floor = !app.other_rooms_on_plan().is_empty();
    let whole_floor = app.view3d.whole_floor;
    ui.horizontal_wrapped(|ui| {
        let v = &mut app.view3d;
        ui.selectable_value(&mut v.shading, Shading::FalseColour, "False colour");
        ui.selectable_value(&mut v.shading, Shading::Brightness, "Brightness");
        ui.separator();
        ui.checkbox(&mut v.show_workplane, "Workplane");
        if app.room.underlay.is_some() {
            ui.checkbox(&mut v.show_underlay, "Floor plan");
        }
        if !app.room.obstructions.is_empty() {
            ui.checkbox(&mut v.show_buildings, "Buildings");
        }
        if has_floor {
            ui.checkbox(&mut v.whole_floor, "Whole floor")
                .on_hover_text("Show the other rooms taken from this floor plan, with their electric light");
        }
        ui.separator();
        if ui.button("Reset view").clicked() {
            let (shading, show, plan, buildings, floor) = (v.shading, v.show_workplane, v.show_underlay, v.show_buildings, v.whole_floor);
            *v = View3d {
                gpu: v.gpu.take(),
                shading,
                show_workplane: show,
                show_underlay: plan,
                show_buildings: buildings,
                whole_floor: floor,
                export_status: v.export_status.clone(),
                exporting: v.exporting.clone(),
                ..View3d::default()
            };
        }
        if ui.button("Save image…").on_hover_text("Save the 3D view, with its legend, as a PNG").clicked()
            && v.last_rect.is_positive()
            && let Some(mut path) = rfd::FileDialog::new()
                .set_title("Save 3D view")
                .add_filter("PNG image", &["png"])
                .set_file_name("rglight-3d.png")
                .save_file()
        {
            if path.extension().is_none() {
                path.set_extension("png");
            }
            *v.export_status.lock().unwrap_or_else(|p| p.into_inner()) = None;
            v.exporting.store(true, Ordering::Relaxed);
            let exporting = v.exporting.clone();
            let (rect, status, ctx) = (v.last_rect, v.export_status.clone(), ui.ctx().clone());
            let ppp = ctx.pixels_per_point();
            ui.ctx().request_screenshot(move |image| {
                exporting.store(false, Ordering::Relaxed);
                let crop = image.region(&rect, Some(ppp));
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let outcome = match save_png(&path, &crop) {
                    Ok(()) => (true, format!("Saved {name} ({}×{})", crop.resolution()[0], crop.resolution()[1])),
                    Err(e) => (false, format!("Could not save {name}: {e}")),
                };
                *status.lock().unwrap_or_else(|p| p.into_inner()) = Some(outcome);
                ctx.request_repaint();
            });
        }
        if let Some((ok, msg)) = v.export_status.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
            let colour = if *ok { ui.visuals().weak_text_color() } else { Color32::from_rgb(220, 80, 80) };
            ui.colored_label(colour, msg);
        }
    });
    // Showing the whole floor needs the other rooms calculated.
    if app.view3d.whole_floor != whole_floor {
        app.recalculate_now();
    }

    let Some(rs) = frame.wgpu_render_state() else {
        ui.label("The 3D view needs the wgpu renderer.");
        return;
    };
    let (resp, painter) = ui.allocate_painter(ui.available_size(), Sense::drag());
    let rect = resp.rect;
    app.view3d.last_rect = rect;
    let layer = app.shown_layer();
    // Hold the solution locally so the view settings can change below.
    let day = app.daylight.as_ref().filter(|_| layer == Layer::DaylightFactor).map(|d| d.solution.clone());
    let sun = app.sun.as_ref().filter(|_| matches!(layer, Layer::Sunlight | Layer::SunHours)).map(|s| s.solution.clone());
    let electric = app.solution.clone();
    // An outdoor site has no room surfaces: its ground is drawn from the grid.
    let outdoor = app.room.outdoor;
    let sol: Option<&RadiositySolution> = match (&day, &sun, &electric) {
        (Some(d), _, _) => Some(&d.radiosity),
        (None, Some(s), _) => Some(&s.radiosity),
        (None, None, Some(s)) => Some(s),
        (None, None, None) if outdoor && app.result.is_some() && !app.luminaires.is_empty() => None,
        (None, None, None) => {
            let msg = if app.daylight.is_some() || app.sun.is_some() {
                "No luminaires yet: choose a daylight view above, or import a luminaire file"
            } else {
                "Import a luminaire file (IES or EULUMDAT) to start"
            };
            painter.text(rect.center(), Align2::CENTER_CENTER, msg, FontId::proportional(18.0), ui.visuals().weak_text_color());
            return;
        }
    };

    // Camera controls: framing the room, or the whole floor when it is shown.
    let (mut min, mut max) = crate::app::bounds(&app.outline);
    for o in other_rooms(app, &app.view3d, layer) {
        let (lo, hi) = crate::app::bounds(&o.outline);
        (min, max) = (min.min(lo + o.shift), max.max(hi + o.shift));
    }
    let span = max - min;
    let height = if outdoor {
        app.luminaires.iter().map(|l| l.position.z).fold(1.0, f64::max)
    } else {
        crate::room::ceiling(&app.room, &app.outline).range_over(&app.outline).1
    };
    let extent = span.x.max(span.y).max(height) as f32;
    let v = &mut app.view3d;
    if resp.dragged_by(egui::PointerButton::Primary) {
        let d = resp.drag_delta();
        v.yaw -= d.x * 0.008;
        v.pitch = (v.pitch + d.y * 0.008).clamp(-1.45, 1.45);
    }
    let target = ((min + max) * 0.5).extend(height * 0.5).as_vec3() + v.pan;
    let dir = Vec3::new(v.pitch.cos() * v.yaw.cos(), v.pitch.cos() * v.yaw.sin(), v.pitch.sin());
    let distance = extent * 2.3 * v.zoom;
    let eye = target + dir * distance;
    if resp.dragged_by(egui::PointerButton::Secondary) || resp.dragged_by(egui::PointerButton::Middle) {
        let d = resp.drag_delta();
        let right = Vec3::Z.cross(dir).normalize_or_zero();
        let up = dir.cross(right);
        let k = distance / rect.height().max(1.0);
        v.pan += (-right * d.x + up * d.y) * k;
    }
    if resp.hovered() {
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        v.zoom = (v.zoom * (-scroll * 0.0015).exp()).clamp(0.15, 6.0);
    }

    let ppp = ui.ctx().pixels_per_point();
    let size = [
        ((rect.width() * ppp) as u32).clamp(1, 4096),
        ((rect.height() * ppp) as u32).clamp(1, 4096),
    ];
    let aspect = size[0] as f32 / size[1] as f32;
    let proj = Mat4::perspective_rh(45f32.to_radians(), aspect, distance * 0.01, distance * 10.0);
    let view = Mat4::look_at_rh(eye, target, Vec3::Z);

    let mesh = match sol {
        Some(sol) => build_mesh(app, sol, &app.view3d, layer),
        None => site_mesh(app, &app.view3d),
    };
    let gpu = app.view3d.gpu.get_or_insert_with(|| Gpu::new(rs));
    let id = gpu.ensure_target(rs, size);
    gpu.render(rs, proj * view, eye, &mesh.vertices, &mesh.indices);
    painter.image(id, rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);

    // Hover read-out: cast a ray through the pointer and report the light where it lands.
    if let Some(pos) = resp.hover_pos()
        && !resp.dragged()
    {
        let inv = (proj * view).inverse();
        let x = (pos.x - rect.left()) / rect.width() * 2.0 - 1.0;
        let y = 1.0 - (pos.y - rect.top()) / rect.height() * 2.0;
        let near = inv.project_point3(Vec3::new(x, y, 0.0)).as_dvec3();
        let far = inv.project_point3(Vec3::new(x, y, 1.0)).as_dvec3();
        let hit = match sol {
            Some(sol) => pick(app, sol, eye.as_dvec3(), near, (far - near).normalize(), layer),
            None => site_pick(app, near, (far - near).normalize()),
        };
        if let Some(hit) = hit.as_ref().filter(|h| h.opening) {
            resp.clone().on_hover_ui_at_pointer(|ui| {
                ui.strong(&hit.what);
                ui.label(RichText::new("lets daylight in").weak());
            });
        } else if let Some(hit) = hit.as_ref().filter(|_| layer == Layer::Emergency)
            && let Some(e) = &app.emergency
        {
            let v = e.at(hit.point + hit.normal * 1e-6, hit.normal);
            resp.clone().on_hover_ui_at_pointer(|ui| {
                ui.strong(&hit.what);
                let p = hit.point;
                ui.label(format!("x {:.2}  y {:.2}  z {:.2} m", p.x, p.y, p.z));
                ui.label(RichText::new(format!("emergency {v:.2} lx")).monospace().strong());
                ui.label(RichText::new("direct light from the emergency luminaires").weak().small());
            });
        } else if let Some(hit) = hit.as_ref().filter(|_| layer == Layer::SunHours)
            && let Some(h) = &app.sun_hours
        {
            let hours = h.at(hit.point + hit.normal * 1e-6, hit.normal);
            resp.clone().on_hover_ui_at_pointer(|ui| {
                ui.strong(&hit.what);
                let p = hit.point;
                ui.label(format!("x {:.2}  y {:.2}  z {:.2} m", p.x, p.y, p.z));
                ui.label(RichText::new(format!("{hours:.1} h of direct sun")).monospace().strong());
            });
        } else if let Some(hit) = hit.as_ref().filter(|_| layer == Layer::Sunlight)
            && let Some((s, d, r)) = app.sunlight_at(hit.point + hit.normal * 1e-6, hit.normal)
        {
            resp.clone().on_hover_ui_at_pointer(|ui| {
                ui.strong(&hit.what);
                let p = hit.point;
                ui.label(format!("x {:.2}  y {:.2}  z {:.2} m", p.x, p.y, p.z));
                ui.label(RichText::new(format!("E = {:.0} lx", s + d + r)).monospace().strong());
                ui.label(if s > 0.0 { format!("direct sun {s:.0} lx") } else { "in shade".to_string() });
                ui.label(format!("sky and ground {d:.0} + reflected {r:.0} lx"));
            });
        } else if let Some(hit) = hit.as_ref().filter(|_| layer == Layer::DaylightFactor)
            && let Some((direct, reflected)) = app.daylight_at(hit.point + hit.normal * 1e-6, hit.normal)
        {
            resp.clone().on_hover_ui_at_pointer(|ui| {
                ui.strong(&hit.what);
                let p = hit.point;
                ui.label(format!("x {:.2}  y {:.2}  z {:.2} m", p.x, p.y, p.z));
                ui.label(RichText::new(format!("D = {:.2} %", direct + reflected)).monospace().strong());
                if app.room.interreflections {
                    ui.label(format!("sky and ground {direct:.2} + reflected {reflected:.2} %"));
                }
            });
        } else if let Some(hit) = hit.as_ref().filter(|h| h.value.is_some()) {
            let e = hit.value.unwrap_or(0.0);
            resp.clone().on_hover_ui_at_pointer(|ui| {
                ui.strong(&hit.what);
                if layer == Layer::Autonomy {
                    ui.label(RichText::new(format!("daylight autonomy {e:.0} %")).monospace().strong());
                    ui.label(RichText::new("share of occupied hours with the target illuminance").weak().small());
                    return;
                }
                if layer == Layer::SunYear {
                    ui.label(RichText::new(format!("{e:.0} h of direct sun a year")).monospace().strong());
                    return;
                }
                ui.label(RichText::new(format!("E = {e:.0} lx")).monospace().strong());
                if let Some(rho) = hit.reflectance {
                    ui.label(format!("L = {:.1} cd/m² (ρ = {:.0} %)", rho * e / std::f64::consts::PI, rho * 100.0));
                }
                ui.label(RichText::new("average over this part of the surface").weak().small());
            });
        } else if let Some(hit) = hit
            && let Some((direct, reflected)) = app.illuminance_at(hit.point + hit.normal * 1e-6, hit.normal)
        {
            let e = direct + reflected;
            resp.clone().on_hover_ui_at_pointer(|ui| {
                ui.strong(&hit.what);
                let p = hit.point;
                ui.label(format!("x {:.2}  y {:.2}  z {:.2} m", p.x, p.y, p.z));
                ui.label(RichText::new(format!("E = {e:.0} lx")).monospace().strong());
                if app.room.interreflections {
                    ui.label(format!("direct {direct:.0} + reflected {reflected:.0} lx"));
                }
                if let Some(rho) = hit.reflectance {
                    let l = rho * e / std::f64::consts::PI;
                    ui.label(format!("L = {l:.1} cd/m² (ρ = {:.0} %)", rho * 100.0));
                }
            });
        }
    }

    // Leave the hint out of the frame being exported.
    if !app.view3d.exporting.load(Ordering::Relaxed) {
        painter.text(
            rect.left_bottom() + Vec2::new(10.0, -8.0),
        Align2::LEFT_BOTTOM,
        "Drag: orbit · right-drag: pan · scroll: zoom",
            FontId::proportional(12.0),
            Color32::from_gray(150),
        );
    }
    if app.view3d.shading == Shading::FalseColour {
        let bar = Rect::from_min_size(Pos2::new(rect.right() - 62.0, rect.top() + 36.0), Vec2::new(16.0, rect.height() - 72.0));
        legend(&painter, bar, mesh.scale_max, layer.unit(), Color32::from_gray(220));
    }
}

/// An outdoor site: the ground in the colours of its illuminance, poles with their
/// luminaires, and the property line coloured by its check before curfew.
fn site_mesh(app: &RGLightApp, view: &View3d) -> Mesh {
    let mut mesh = Mesh { vertices: Vec::new(), indices: Vec::new(), scale_max: 1e-9 };
    let Some(r) = &app.result else { return mesh };
    let scale_max = r.stats.max.max(1e-9);
    mesh.scale_max = scale_max;
    let avg = r.stats.avg.max(1e-9);
    let colour = |e: f64| -> Rgba {
        match view.shading {
            Shading::FalseColour => Rgba::from(false_colour(e / scale_max)),
            Shading::Brightness => {
                let g = (1.0 - (-e / avg * std::f64::consts::LN_2).exp()) as f32;
                Rgba::from_rgb(g, g, g * 0.97)
            }
        }
    };
    // The site, a little below the grid, for any part the grid leaves out.
    let ground = Rgba::from_rgb(0.35, 0.36, 0.34);
    for piece in calc::geometry::convex_pieces(&app.outline) {
        let pts: Vec<Vec3> = piece.iter().map(|p| p.as_vec2().extend(-0.01)).collect();
        let cols = vec![ground; pts.len()];
        mesh.polygon(&pts, &cols, Vec3::Z, false);
    }
    let g = &app.grid;
    let (du, dv) = (g.u / g.nu as f64, g.v / g.nv as f64);
    let mut cells = Vec::new();
    for j in 0..r.nv {
        for i in 0..r.nu {
            let e = r.at(i, j);
            if e.is_finite() {
                let c0 = g.origin + du * i as f64 + dv * j as f64;
                cells.push(([c0, c0 + du, c0 + du + dv, c0 + dv].map(v3), colour(e)));
            }
        }
    }
    for (q, c) in cells {
        mesh.quad(q, [c; 4], Vec3::Z, false);
    }
    // Poles: thin grey posts up to each luminaire.
    let pole = Rgba::from_rgb(0.5, 0.5, 0.52);
    for l in &app.luminaires {
        let (x, y, top) = (l.position.x as f32, l.position.y as f32, (l.position.z - 0.05).max(0.0) as f32);
        let h = 0.04f32;
        let c = [Vec3::new(x - h, y - h, 0.0), Vec3::new(x + h, y - h, 0.0), Vec3::new(x + h, y + h, 0.0), Vec3::new(x - h, y + h, 0.0)];
        for k in 0..4 {
            let (a, b) = (c[k], c[(k + 1) % 4]);
            let n = (a + b - Vec3::new(2.0 * x, 2.0 * y, 0.0)).normalize_or_zero();
            mesh.quad([a, b, b + Vec3::Z * top, a + Vec3::Z * top], [pole; 4], n, false);
        }
    }
    luminaire_boxes(&mut mesh, &app.luminaires, &calc::ceiling::Ceiling::flat(1e9), DVec3::ZERO);
    // The property line, as a strip on the ground along each edge.
    if let Some(s) = &app.site {
        let limit = calc::site::trespass_limit(app.room.site.zone, false);
        let n = app.outline.len().min(s.edges);
        for k in 0..n {
            let (a, b) = (app.outline[k].as_vec2(), app.outline[(k + 1) % n].as_vec2());
            let d = (b - a).normalize_or_zero();
            let side = glam::Vec2::new(-d.y, d.x) * 0.12;
            let ok = s.edge_max(k, false) <= limit + 1e-9;
            let c = if ok { Rgba::from_rgb(0.16, 0.6, 0.28) } else { Rgba::from_rgb(0.85, 0.22, 0.2) };
            mesh.quad([a - side, b - side, b + side, a + side].map(|p| p.extend(0.01)), [c; 4], Vec3::Z, false);
        }
    }
    mesh
}

/// The point of the site's ground under the pointer.
fn site_pick(app: &RGLightApp, origin: DVec3, dir: DVec3) -> Option<Hit> {
    let z = app.grid.origin.z;
    if dir.z.abs() < 1e-12 {
        return None;
    }
    let t = (z - origin.z) / dir.z;
    let q = origin + dir * t;
    (t > 0.0 && calc::geometry::contains(&app.outline, q.truncate())).then(|| Hit {
        what: "Ground".into(),
        point: q,
        normal: DVec3::Z,
        reflectance: None,
        opening: false,
        value: None,
    })
}

/// What the pointer is over in the 3D view.
struct Hit {
    what: String,
    point: DVec3,
    /// The side of the surface facing the viewer.
    normal: DVec3,
    /// Diffuse reflectance, for room surfaces and furniture.
    reflectance: Option<f64>,
    /// A window or rooflight.
    opening: bool,
    /// Maintained illuminance, for surfaces of the other rooms of the floor (lx).
    value: Option<f64>,
}

/// Per-patch values of a year layer, when they belong to the patches shown.
fn year_patches<'a>(app: &'a RGLightApp, sol: &RadiositySolution, layer: Layer) -> Option<&'a [f64]> {
    let y = app.year.as_ref()?;
    let v = match layer {
        Layer::Autonomy => &y.patch_autonomy,
        Layer::SunYear => &y.patch_sun,
        _ => return None,
    };
    (v.len() == sol.patches.len()).then_some(v.as_slice())
}

/// The workplane grid for the light being shown.
fn shown_grid(app: &RGLightApp, layer: Layer) -> Option<&GridResult> {
    app.layer_grid(layer)
}

/// Nearest visible surface along a ray, using the same rule as the shader
/// (surfaces are hidden when seen from behind).
fn pick(app: &RGLightApp, sol: &RadiositySolution, eye: DVec3, origin: DVec3, dir: DVec3, layer: Layer) -> Option<Hit> {
    let mut best: Option<(f64, Hit)> = None;
    let mut consider = |t: f64, hit: Hit| {
        if best.as_ref().is_none_or(|(bt, _)| t < *bt) {
            best = Some((t, hit));
        }
    };
    let year = year_patches(app, sol, layer);
    for (k, p) in sol.patches.iter().enumerate() {
        let denom = p.normal.dot(dir);
        if denom.abs() < 1e-12 {
            continue;
        }
        let t = p.normal.dot(p.centre - origin) / denom;
        if t <= 0.0 {
            continue;
        }
        let q = origin + dir * t;
        if p.normal.dot(eye - q) < 0.0 {
            continue;
        }
        let n = p.polygon.len();
        let inside = (0..n).all(|k| {
            let (a, b) = (p.polygon[k], p.polygon[(k + 1) % n]);
            (b - a).cross(q - a).dot(p.normal) >= -1e-9
        });
        if inside {
            let what = app.surface_name(p.surface);
            let opening = matches!(p.surface, Surface::Opening(_));
            let value = year.map(|v| v[k]);
            consider(t, Hit { what, point: q, normal: p.normal, reflectance: Some(app.display_reflectance(p.surface)), opening, value });
        }
    }
    // The other rooms of the floor: their patch values.
    for o in other_rooms(app, &app.view3d, layer) {
        let shift = o.shift.extend(0.0);
        let s = &o.solution;
        for (k, p) in s.patches.iter().enumerate() {
            let denom = p.normal.dot(dir);
            if denom.abs() < 1e-12 {
                continue;
            }
            let t = p.normal.dot(p.centre + shift - origin) / denom;
            let q = origin + dir * t;
            if t <= 0.0 || p.normal.dot(eye - q) < 0.0 {
                continue;
            }
            let n = p.polygon.len();
            let inside = (0..n).all(|m| {
                let (a, b) = (p.polygon[m] + shift, p.polygon[(m + 1) % n] + shift);
                (b - a).cross(q - a).dot(p.normal) >= -1e-9
            });
            if inside {
                let opening = matches!(p.surface, Surface::Opening(_));
                let hit = Hit {
                    what: o.surface_name(p.surface),
                    point: q,
                    normal: p.normal,
                    reflectance: Some(o.display_reflectance(p)),
                    opening,
                    value: Some(s.illuminance(k) * o.maintenance_factor),
                };
                consider(t, hit);
            }
        }
    }
    if app.view3d.show_workplane
        && let Some(r) = shown_grid(app, layer)
    {
        let g = app.layer_calc_grid(layer);
        if dir.z.abs() > 1e-12 {
            let t = (g.origin.z - origin.z) / dir.z;
            let q = origin + dir * t;
            let (fu, fv) = ((q.x - g.origin.x) / g.u.x, (q.y - g.origin.y) / g.v.y);
            if t > 0.0 && (0.0..1.0).contains(&fu) && (0.0..1.0).contains(&fv) {
                let (i, j) = ((fu * g.nu as f64) as usize, (fv * g.nv as f64) as usize);
                if r.at(i, j).is_finite() {
                    let normal = if eye.z >= g.origin.z { DVec3::Z } else { -DVec3::Z };
                    let value = matches!(layer, Layer::Autonomy | Layer::SunYear).then(|| r.at(i, j));
                    consider(t, Hit { what: "Workplane".into(), point: q, normal, reflectance: None, opening: false, value });
                }
            }
        }
    }
    best.map(|(_, h)| h)
}
fn save_png(path: &Path, image: &egui::ColorImage) -> Result<(), String> {
    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), image.resolution()[0] as u32, image.resolution()[1] as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(image.as_raw()).map_err(|e| e.to_string())?;
    writer.finish().map_err(|e| e.to_string())
}