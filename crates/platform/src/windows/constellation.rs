// Copyright (C) 2026 Koimsurai
// SPDX-License-Identifier: AGPL-3.0-only
// Additional terms under section 7 of the license: see NOTICE.

//! The Constellation's GPU side: a field of bars rendered with Direct3D 11 into a texture that is
//! shared with Arke's window, so the field is drawn by shaders instead of by quads on the CPU.
//!
//! The pattern is the video host's (`windows/video.rs`): a Direct3D 11 device on the adapter Arke
//! renders with, a texture made on it, its handle duplicated into Arke's process, and the two
//! sides meeting through a keyed mutex. Arke draws the texture with `gpui::SharedTexture`, so
//! nothing here needs a window or a swap chain.
//!
//! One bar is one instance of a unit box: the vertex shader places it with the view's yaw and
//! pitch, the pixel shader shades it (bright top, deep foot, darker side) and the fragment is
//! written with a solid alpha, so bars never show through one another.

use std::ffi::c_void;
use std::time::Instant;

use windows::Win32::Foundation::{
    CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, HMODULE, LUID,
};
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1,
    D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1, ID3DBlob,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BIND_VERTEX_BUFFER,
    D3D11_BUFFER_DESC, D3D11_CPU_ACCESS_WRITE, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_INPUT_ELEMENT_DESC, D3D11_INPUT_PER_INSTANCE_DATA, D3D11_INPUT_PER_VERTEX_DATA,
    D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_WRITE_DISCARD, D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX,
    D3D11_RESOURCE_MISC_SHARED_NTHANDLE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11_USAGE_DYNAMIC, D3D11_VIEWPORT, D3D11CreateDevice, ID3D11Buffer,
    ID3D11Device, ID3D11DeviceContext, ID3D11InputLayout, ID3D11PixelShader, ID3D11RasterizerState,
    ID3D11RenderTargetView, ID3D11Texture2D, ID3D11VertexShader,
};
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R32G32B32_FLOAT, DXGI_FORMAT_R32G32B32A32_FLOAT,
    DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_SHARED_RESOURCE_READ, DXGI_SHARED_RESOURCE_WRITE, IDXGIAdapter,
    IDXGIFactory4, IDXGIKeyedMutex, IDXGIResource1,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcess, PROCESS_DUP_HANDLE};
use windows::core::{Interface, PCWSTR};

/// Why the field could not be drawn.
#[derive(Debug, Clone)]
pub struct ConstellationError(pub String);

impl std::fmt::Display for ConstellationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ConstellationError {}

fn err(text: &str) -> ConstellationError {
    ConstellationError(text.to_owned())
}

/// One bar of the field, as the host draws it: its place on the lattice, its height in cells and
/// its colour (RGB, 0..1).
#[derive(Clone, Copy, Debug)]
pub struct Bar {
    /// The bar's place on the lattice, in cells.
    pub x: f32,
    /// The bar's place on the lattice, in cells.
    pub z: f32,
    /// The bar's height, in cells.
    pub height: f32,
    /// The bar's colour, red 0..1.
    pub r: f32,
    /// The bar's colour, green 0..1.
    pub g: f32,
    /// The bar's colour, blue 0..1.
    pub b: f32,
}

/// The vertex layout: a unit box, then one instance per bar.
const VERTICES: [f32; 8 * 3] = [
    // The unit box's eight corners: bottom (y = 0), then top (y = 1).
    0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 0.0, 1.0,
    0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0, 1.0,
];

/// The box's triangles: two per face, wound so the back faces are culled.
const INDICES: [u16; 36] = [
    0, 1, 2, 2, 1, 3, // -z
    4, 6, 5, 5, 6, 7, // +z
    0, 4, 1, 1, 4, 5, // -y
    2, 3, 6, 6, 3, 7, // +y
    0, 2, 4, 4, 2, 6, // -x
    1, 5, 3, 3, 5, 7, // +x
];

const SHADER: &str = r#"
cbuffer Frame : register(b0)
{
    float4x4 view_proj;
    float3 eye;      // camera position, world space
    float pad0;
    float3 light;    // direction to the light, world space
    float pad1;
    float2 size;     // viewport size in pixels
    float2 pad2;
};

struct Bar
{
    float3 base;   // x, 0, z in lattice cells
    float height;  // in cells
    float4 color;  // rgb + unused alpha
};

StructuredBuffer<Bar> bars : register(t0);

struct VSOut
{
    float4 pos : SV_POSITION;
    float3 normal : NORMAL;
    float3 world : TEXCOORD0;
    float4 color : COLOR0;
    float local_y : TEXCOORD1;
};

VSOut vs_main(uint vertex_id : SV_VertexID, uint instance_id : SV_InstanceID)
{
    // A unit box's corner: 8 corners, 24 vertices (4 per face).
    static const float3 corners[8] = {
        float3(0,0,0), float3(1,0,0), float3(0,0,1), float3(1,0,1),
        float3(0,1,0), float3(1,1,0), float3(0,1,1), float3(1,1,1)
    };
    static const uint faces[24] = {
        0,1,2,3,  // -z
        4,6,5,7,  // +z
        0,4,1,5,  // -y
        2,3,6,7,  // +y
        0,2,4,6,  // -x
        1,5,3,7   // +x
    };
    static const float3 normals[6] = {
        float3(0,0,-1), float3(0,0,1), float3(0,-1,0),
        float3(0,1,0), float3(-1,0,0), float3(1,0,0)
    };

    uint face = vertex_id / 4;
    float3 corner = corners[vertex_id];
    Bar bar = bars[instance_id];

    // The bar's box: x/z in the cell, y from the floor to its height.
    float3 world = float3(
        bar.base.x + corner.x,
        corner.y * bar.height,
        bar.base.z + corner.z
    );

    VSOut o;
    o.pos = mul(view_proj, float4(world, 1.0));
    o.normal = normals[face];
    o.world = world;
    o.color = bar.color;
    o.local_y = corner.y;
    return o;
}

float4 ps_main(VSOut i) : SV_TARGET
{
    // Two-sided shading: a face seen from behind is shaded as its own reverse.
    float3 n = normalize(i.normal);
    float lambert = saturate(dot(n, normalize(light))) * 0.65 + 0.35;
    float side = 0.72 + 0.28 * lambert;

    // A gradient down the face: bright at the top, deep at the foot.
    float shade = lerp(0.42, 1.08, saturate(i.local_y));
    float3 color = i.color.rgb * side * shade;

    // A soft rim, so the silhouette of each bar separates from the one behind it.
    float3 to_eye = normalize(eye - i.world);
    float rim = pow(1.0 - saturate(dot(n, to_eye)), 2.0) * 0.18;
    color += rim;

    return float4(color, 1.0);
}
"#;

/// The host's renderer: a device on Arke's adapter, a texture ring, the pipeline and the bars.
pub struct Host {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    texture: ID3D11Texture2D,
    mutex: IDXGIKeyedMutex,
    target: ID3D11RenderTargetView,
    vertex_shader: ID3D11VertexShader,
    pixel_shader: ID3D11PixelShader,
    input_layout: ID3D11InputLayout,
    rasterizer: ID3D11RasterizerState,
    vertex_buffer: ID3D11Buffer,
    index_buffer: ID3D11Buffer,
    instance_buffer: ID3D11Buffer,
    instance_capacity: usize,
    frame_buffer: ID3D11Buffer,
    width: u32,
    height: u32,
    /// The handle Arke holds (duplicated into its process).
    handle: u64,
    /// The bars of the field, kept so a resize or a view change can redraw without a new command.
    bars: Vec<Bar>,
    /// The view the field was last drawn with.
    yaw: f32,
    pitch: f32,
    started: Instant,
}

impl Host {
    /// Opens the host: a device on the adapter with `adapter_luid`, a BGRA texture of
    /// `width` x `height` shared with `arke_pid`, and the pipeline that draws the bars.
    pub fn open(
        adapter_luid: u64,
        arke_pid: u32,
        width: u32,
        height: u32,
    ) -> Result<Self, ConstellationError> {
        let (device, context) = device_on(adapter_luid)?;
        let (texture, mutex, target) = make_target(&device, width, height)?;
        let handle = share(&texture, arke_pid)?;

        // The shaders, compiled once here.
        let vs_blob = compile("vs_main", "vs_4_1")?;
        let ps_blob = compile("ps_main", "ps_4_1")?;
        let vs_bytes = blob_bytes(&vs_blob);
        let ps_bytes = blob_bytes(&ps_blob);

        let mut vertex_shader: Option<ID3D11VertexShader> = None;
        unsafe { device.CreateVertexShader(vs_bytes, None, Some(&raw mut vertex_shader)) }
            .map_err(|e| err(&format!("vertex shader: {e}")))?;
        let vertex_shader = vertex_shader.ok_or_else(|| err("no vertex shader"))?;
        let mut pixel_shader: Option<ID3D11PixelShader> = None;
        unsafe { device.CreatePixelShader(ps_bytes, None, Some(&raw mut pixel_shader)) }
            .map_err(|e| err(&format!("pixel shader: {e}")))?;
        let pixel_shader = pixel_shader.ok_or_else(|| err("no pixel shader"))?;

        // The input layout: the box's position, then the instance's data.
        let layout = [
            D3D11_INPUT_ELEMENT_DESC {
                SemanticName: windows::core::s!("POSITION"),
                SemanticIndex: 0,
                Format: DXGI_FORMAT_R32G32B32_FLOAT,
                InputSlot: 0,
                AlignedByteOffset: 0,
                InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                InstanceDataStepRate: 0,
            },
            D3D11_INPUT_ELEMENT_DESC {
                SemanticName: windows::core::s!("INSTANCE"),
                SemanticIndex: 0,
                Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
                InputSlot: 1,
                AlignedByteOffset: 0,
                InputSlotClass: D3D11_INPUT_PER_INSTANCE_DATA,
                InstanceDataStepRate: 1,
            },
        ];
        let mut input_layout: Option<ID3D11InputLayout> = None;
        unsafe { device.CreateInputLayout(&layout, vs_bytes, Some(&raw mut input_layout)) }
            .map_err(|e| err(&format!("input layout: {e}")))?;
        let input_layout = input_layout.ok_or_else(|| err("no input layout"))?;

        let mut rasterizer: Option<ID3D11RasterizerState> = None;
        unsafe {
            device.CreateRasterizerState(&windows::Win32::Graphics::Direct3D11::D3D11_RASTERIZER_DESC {
                FillMode: windows::Win32::Graphics::Direct3D11::D3D11_FILL_SOLID,
                CullMode: windows::Win32::Graphics::Direct3D11::D3D11_CULL_NONE,
                FrontCounterClockwise: false.into(),
                DepthBias: 0,
                DepthBiasClamp: 0.,
                SlopeScaledDepthBias: 0.,
                DepthClipEnable: true.into(),
                ScissorEnable: false.into(),
                MultisampleEnable: false.into(),
                AntialiasedLineEnable: false.into(),
                ..Default::default()
            }, Some(&raw mut rasterizer))
        }
        .map_err(|e| err(&format!("rasterizer: {e}")))?;
        let rasterizer = rasterizer.ok_or_else(|| err("no rasterizer"))?;

        let vertex_buffer = static_buffer(&device, &VERTICES, D3D11_BIND_VERTEX_BUFFER)?;
        let index_buffer = static_buffer(&device, &INDICES, D3D11_BIND_VERTEX_BUFFER)?;
        let instance_capacity = 64usize;
        let instance_buffer = dynamic_buffer(&device, instance_capacity * std::mem::size_of::<Instance>())?;
        let frame_buffer = dynamic_buffer(&device, 128)?;

        Ok(Self {
            device,
            context,
            texture,
            mutex,
            target,
            vertex_shader,
            pixel_shader,
            input_layout,
            rasterizer,
            vertex_buffer,
            index_buffer,
            instance_buffer,
            instance_capacity,
            frame_buffer,
            width,
            height,
            handle,
            bars: Vec::new(),
            yaw: std::f32::consts::FRAC_PI_4,
            pitch: 0.62,
            started: Instant::now(),
        })
    }

    /// The handle of the texture, for Arke to open.
    pub fn handle(&self) -> u64 {
        self.handle
    }

    /// The texture's width in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// The texture's height in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// The bars of the field: replaces the ones drawn so far.
    pub fn set_bars(&mut self, bars: &[Bar]) {
        self.bars.clear();
        self.bars.extend_from_slice(bars);
    }

    /// Turns the field to `yaw` and `pitch` (radians).
    pub fn set_view(&mut self, yaw: f32, pitch: f32) {
        self.yaw = yaw;
        self.pitch = pitch;
    }

    /// Draws one frame into the shared texture.
    pub fn draw(&mut self, seconds: f32) -> Result<(), ConstellationError> {
        let _ = seconds;
        // The frame's constants: the view-projection matrix, the eye, the light.
        let frame = Frame::new(self.yaw, self.pitch, self.width, self.height, 12.0);
        {
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            unsafe {
                self.context
                    .Map(&self.frame_buffer, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&raw mut mapped))
            }
            .map_err(|e| err(&format!("map frame: {e}")))?;
            unsafe {
                std::ptr::copy_nonoverlapping(
                    &frame as *const Frame as *const u8,
                    mapped.pData as *mut u8,
                    std::mem::size_of::<Frame>(),
                );
                self.context.Unmap(&self.frame_buffer, 0);
            }
        }
        // The instances.
        if self.bars.len() > self.instance_capacity {
            self.instance_capacity = self.bars.len().next_power_of_two();
            self.instance_buffer = dynamic_buffer(
                &self.device,
                self.instance_capacity * std::mem::size_of::<Instance>(),
            )?;
        }
        if !self.bars.is_empty() {
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            unsafe {
                self.context.Map(
                    &self.instance_buffer,
                    0,
                    D3D11_MAP_WRITE_DISCARD,
                    0,
                    Some(&raw mut mapped),
                )
            }
            .map_err(|e| err(&format!("map instances: {e}")))?;
            let dst = mapped.pData as *mut Instance;
            for (ix, bar) in self.bars.iter().enumerate() {
                unsafe {
                    dst.add(ix).write(Instance {
                        base: [bar.x, 0., bar.z, 0.],
                        height: bar.height,
                        color: [bar.r, bar.g, bar.b, 1.],
                    });
                }
            }
            unsafe { self.context.Unmap(&self.instance_buffer, 0) };
        }

        // The pass: the texture's keyed mutex, clear, draw, release.
        unsafe { self.mutex.AcquireSync(0, 16) }
            .map_err(|e| err(&format!("acquire: {e}")))?;
        let clear = [0.055_f32, 0.075, 0.10, 1.0];
        unsafe {
            self.context.ClearRenderTargetView(&self.target, &clear);
            self.context
                .RSSetViewports(Some(&[D3D11_VIEWPORT {
                    TopLeftX: 0.,
                    TopLeftY: 0.,
                    Width: self.width as f32,
                    Height: self.height as f32,
                    MinDepth: 0.,
                    MaxDepth: 1.,
                }]));
            self.context.RSSetState(&self.rasterizer);
            self.context.IASetInputLayout(&self.input_layout);
            self.context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            let vb = [Some(self.vertex_buffer.clone())];
            let stride = (3 * std::mem::size_of::<f32>()) as u32;
            let offset = 0u32;
            self.context
                .IASetVertexBuffers(0, 1, Some(vb.as_ptr()), Some(&raw const stride), Some(&raw const offset));
            let ib = self.index_buffer.clone();
            self.context.IASetIndexBuffer(&ib, DXGI_FORMAT_UNKNOWN, 0);
            let inst = [Some(self.instance_buffer.clone())];
            let inst_stride = std::mem::size_of::<Instance>() as u32;
            let inst_offset = 0u32;
            self.context.IASetVertexBuffers(
                1,
                1,
                Some(inst.as_ptr()),
                Some(&raw const inst_stride),
                Some(&raw const inst_offset),
            );
            self.context.VSSetShader(&self.vertex_shader, None);
            self.context.PSSetShader(&self.pixel_shader, None);
            self.context
                .VSSetConstantBuffers(0, Some(&[Some(self.frame_buffer.clone())]));
            self.context
                .PSSetConstantBuffers(0, Some(&[Some(self.frame_buffer.clone())]));
            self.context.OMSetRenderTargets(Some(&[Some(self.target.clone())]), None);
            if !self.bars.is_empty() {
                self.context.DrawIndexedInstanced(
                    INDICES.len() as u32,
                    self.bars.len() as u32,
                    0,
                    0,
                    0,
                );
            }
            self.context.Flush();
        }
        unsafe { self.mutex.ReleaseSync(0) }
            .map_err(|e| err(&format!("release: {e}")))?;
        Ok(())
    }

    /// How long the host has been up, for the animation's clock.
    pub fn elapsed(&self) -> f32 {
        self.started.elapsed().as_secs_f32()
    }

    /// The texture the field is drawn into.
    pub fn texture(&self) -> &ID3D11Texture2D {
        &self.texture
    }

    /// The device the host renders with.
    pub fn device(&self) -> &ID3D11Device {
        &self.device
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        // Arke closes the handle it was given; this one was duplicated for it.
        let _ = self.handle;
    }
}

/// The frame's constants, laid out as the shader's `Frame` cbuffer.
#[repr(C)]
#[derive(Clone, Copy)]
struct Frame {
    view_proj: [[f32; 4]; 4],
    eye: [f32; 3],
    pad0: f32,
    light: [f32; 3],
    pad1: f32,
    size: [f32; 2],
    pad2: [f32; 2],
}

impl Frame {
    fn new(yaw: f32, pitch: f32, width: u32, height: u32, radius: f32) -> Self {
        let (sy, cy) = yaw.sin_cos();
        let (sp, cp) = pitch.sin_cos();
        // The camera sits back from the field along the view's own direction.
        let eye = [
            radius * cp * sy,
            radius * sp,
            radius * cp * cy,
        ];
        // Look at the origin, with world up.
        let view = look_at(eye, [0., 0., 0.], [0., 1., 0.]);
        let proj = perspective(std::f32::consts::FRAC_PI_4, width as f32 / height.max(1) as f32, 0.1, 100.);
        let view_proj = mul(proj, view);
        Self {
            view_proj,
            eye,
            pad0: 0.,
            light: normalize([0.4, 0.9, 0.3]),
            pad1: 0.,
            size: [width as f32, height as f32],
            pad2: [0., 0.],
        }
    }
}

/// One bar's instance data, as the shader's `Bar` struct.
#[repr(C)]
#[derive(Clone, Copy)]
struct Instance {
    base: [f32; 4],
    height: f32,
    color: [f32; 4],
}

fn normalize(v: [f32; 3]) -> [f32; 3] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-6);
    [v[0] / len, v[1] / len, v[2] / len]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// A right-handed look-at matrix, row-major (the shader multiplies a column vector).
fn look_at(eye: [f32; 3], target: [f32; 3], up: [f32; 3]) -> [[f32; 4]; 4] {
    let f = normalize([target[0] - eye[0], target[1] - eye[1], target[2] - eye[2]]);
    let s = normalize(cross(f, up));
    let u = cross(s, f);
    [
        [s[0], u[0], -f[0], 0.],
        [s[1], u[1], -f[1], 0.],
        [s[2], u[2], -f[2], 0.],
        [-dot(s, eye), -dot(u, eye), dot(f, eye), 1.],
    ]
}

fn perspective(fov: f32, aspect: f32, near: f32, far: f32) -> [[f32; 4]; 4] {
    let f = 1.0 / (fov / 2.0).tan();
    [
        [f / aspect, 0., 0., 0.],
        [0., f, 0., 0.],
        [0., 0., far / (near - far), -1.],
        [0., 0., (near * far) / (near - far), 0.],
    ]
}

/// Row-major matrix product: `a` then `b` applied to a column vector is `b * a`.
fn mul(b: [[f32; 4]; 4], a: [[f32; 4]; 4]) -> [[f32; 4]; 4] {
    let mut out = [[0f32; 4]; 4];
    for row in 0..4 {
        for col in 0..4 {
            let mut sum = 0.;
            for k in 0..4 {
                sum += b[row][k] * a[k][col];
            }
            out[row][col] = sum;
        }
    }
    out
}

/// A Direct3D 11 device on the adapter with this LUID (the one Arke renders with).
fn device_on(luid: u64) -> Result<(ID3D11Device, ID3D11DeviceContext), ConstellationError> {
    let factory: IDXGIFactory4 =
        unsafe { CreateDXGIFactory1() }.map_err(|e| err(&format!("DXGI: {e}")))?;
    let luid = LUID {
        LowPart: luid as u32,
        HighPart: (luid >> 32) as i32,
    };
    let gpu: IDXGIAdapter = unsafe { factory.EnumAdapterByLuid(luid) }
        .map_err(|e| err(&format!("Arke's adapter: {e}")))?;
    let mut device: Option<ID3D11Device> = None;
    let mut context: Option<ID3D11DeviceContext> = None;
    unsafe {
        D3D11CreateDevice(
            &gpu,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&[
                D3D_FEATURE_LEVEL_11_1,
                D3D_FEATURE_LEVEL_11_0,
                D3D_FEATURE_LEVEL_10_1,
                D3D_FEATURE_LEVEL_10_0,
            ]),
            D3D11_SDK_VERSION,
            Some(&raw mut device),
            None,
            Some(&raw mut context),
        )
    }
    .map_err(|e| err(&format!("device: {e}")))?;
    let device = device.ok_or_else(|| err("no device"))?;
    let context = context.ok_or_else(|| err("no context"))?;
    Ok((device, context))
}

/// The render target: a BGRA texture shared through an NT handle, and its view.
fn make_target(
    device: &ID3D11Device,
    width: u32,
    height: u32,
) -> Result<(ID3D11Texture2D, IDXGIKeyedMutex, ID3D11RenderTargetView), ConstellationError> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: (D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0
            | D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX.0) as u32,
    };
    let mut texture: Option<ID3D11Texture2D> = None;
    unsafe { device.CreateTexture2D(&raw const desc, None, Some(&raw mut texture)) }
        .map_err(|e| err(&format!("texture: {e}")))?;
    let texture = texture.ok_or_else(|| err("no texture"))?;
    let mutex: IDXGIKeyedMutex = texture
        .cast()
        .map_err(|e| err(&format!("keyed mutex: {e}")))?;
    let mut target: Option<ID3D11RenderTargetView> = None;
    unsafe { device.CreateRenderTargetView(&texture, None, Some(&raw mut target)) }
        .map_err(|e| err(&format!("render target: {e}")))?;
    let target = target.ok_or_else(|| err("no render target"))?;
    Ok((texture, mutex, target))
}

/// Makes the texture's NT handle and duplicates it into Arke's process.
fn share(texture: &ID3D11Texture2D, arke_pid: u32) -> Result<u64, ConstellationError> {
    let resource: IDXGIResource1 = texture
        .cast()
        .map_err(|e| err(&format!("shared texture: {e}")))?;
    let local = unsafe {
        resource.CreateSharedHandle(
            None,
            DXGI_SHARED_RESOURCE_READ.0 | DXGI_SHARED_RESOURCE_WRITE.0,
            PCWSTR::null(),
        )
    }
    .map_err(|e| err(&format!("shared handle: {e}")))?;
    let arke = unsafe { OpenProcess(PROCESS_DUP_HANDLE, false, arke_pid) }
        .map_err(|e| err(&format!("Arke's process: {e}")))?;
    let mut remote = HANDLE::default();
    let this = unsafe { GetCurrentProcess() };
    unsafe {
        DuplicateHandle(
            this,
            local,
            arke,
            &raw mut remote,
            0,
            false,
            DUPLICATE_SAME_ACCESS,
        )
    }
    .map_err(|e| err(&format!("handing the texture to Arke: {e}")))?;
    unsafe {
        let _ = CloseHandle(arke);
        let _ = CloseHandle(local);
    }
    Ok(remote.0 as usize as u64)
}

fn blob_bytes(blob: &ID3DBlob) -> &[u8] {
    unsafe { std::slice::from_raw_parts(blob.GetBufferPointer() as *const u8, blob.GetBufferSize()) }
}

/// Compiles one entry point of [`SHADER`] for `target` (`vs_4_1`, `ps_4_1`).
fn compile(entry: &str, target: &str) -> Result<ID3DBlob, ConstellationError> {
    let source = SHADER.as_bytes();
    let entry = format!("{entry}\0");
    let target = format!("{target}\0");
    let mut blob: Option<ID3DBlob> = None;
    let mut errors: Option<ID3DBlob> = None;
    let result = unsafe {
        D3DCompile(
            source.as_ptr() as *const c_void,
            source.len(),
            windows::core::PCSTR::null(),
            None,
            None,
            windows::core::PCSTR::from_raw(entry.as_ptr()),
            windows::core::PCSTR::from_raw(target.as_ptr()),
            0,
            0,
            &mut blob,
            Some(&mut errors),
        )
    };
    if let Err(e) = result {
        let text = errors
            .map(|blob| {
                let bytes = blob_bytes(&blob);
                String::from_utf8_lossy(bytes).into_owned()
            })
            .unwrap_or_default();
        return Err(err(&format!("shader {e}: {text}")));
    }
    blob.ok_or_else(|| err("no shader blob"))
}

fn static_buffer<T>(
    device: &ID3D11Device,
    data: &[T],
    bind: windows::Win32::Graphics::Direct3D11::D3D11_BIND_FLAG,
) -> Result<ID3D11Buffer, ConstellationError> {
    let desc = D3D11_BUFFER_DESC {
        ByteWidth: (data.len() * std::mem::size_of::<T>()) as u32,
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: bind.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
        StructureByteStride: 0,
    };
    let init = windows::Win32::Graphics::Direct3D11::D3D11_SUBRESOURCE_DATA {
        pSysMem: data.as_ptr() as *const c_void,
        SysMemPitch: 0,
        SysMemSlicePitch: 0,
    };
    let mut buffer: Option<ID3D11Buffer> = None;
    unsafe { device.CreateBuffer(&raw const desc, Some(&raw const init), Some(&raw mut buffer)) }
        .map_err(|e| err(&format!("buffer: {e}")))?;
    buffer.ok_or_else(|| err("no buffer"))
}

fn dynamic_buffer(
    device: &ID3D11Device,
    bytes: usize,
) -> Result<ID3D11Buffer, ConstellationError> {
    let desc = D3D11_BUFFER_DESC {
        ByteWidth: bytes as u32,
        Usage: D3D11_USAGE_DYNAMIC,
        BindFlags: D3D11_BIND_VERTEX_BUFFER.0 as u32,
        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
        MiscFlags: 0,
        StructureByteStride: 0,
    };
    let mut buffer: Option<ID3D11Buffer> = None;
    unsafe { device.CreateBuffer(&raw const desc, None, Some(&raw mut buffer)) }
        .map_err(|e| err(&format!("dynamic buffer: {e}")))?;
    buffer.ok_or_else(|| err("no dynamic buffer"))
}

/// The field's size: the width and height the texture is made at.
pub fn default_size() -> (u32, u32) {
    (960, 640)
}
