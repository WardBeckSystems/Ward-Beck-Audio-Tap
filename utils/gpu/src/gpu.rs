// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The three kernels on the GPU through wgpu (Vulkan on Linux and Windows, Metal on macOS, DX12 on Windows).
//!
//! Each kernel has a plan: the buffers for one size, made once. `run` is one round trip: upload the block, dispatch,
//! copy the result to a read-back buffer, wait, read. `run_resident` is the dispatch and the wait only (the data
//! already on the GPU), so that the bench can tell the transfer from the work.
//!
//! Why plans: a buffer made on each block would cost more than the work. A real host keeps them, as the Tap keeps
//! its mix buffers (docs/ELASTIC-DSP.md R4).

use crate::{BINS, FRAME, HOP};
use wgpu::util::DeviceExt;

/// One GPU device and the three compute pipelines.
pub struct Gpu {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    /// adapter name and backend, for the report
    pub name: String,
    mix: wgpu::ComputePipeline,
    stft: wgpu::ComputePipeline,
    meter: wgpu::ComputePipeline,
}

/// The output of one plan: the storage buffer that the kernel writes and its read-back copy.
struct Out {
    buf: wgpu::Buffer,
    read: wgpu::Buffer,
    bytes: u64,
}

impl Gpu {
    /// Opens the high-performance adapter (a discrete GPU before an integrated one) or gives None.
    ///
    /// Why None and not an error: a host without a GPU or a driver runs the CPU kernels (`crate::cpu`).
    pub fn new() -> Option<Gpu> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            ..Default::default()
        }))
        .ok()?;
        let info = adapter.get_info();
        if info.device_type == wgpu::DeviceType::Cpu {
            return None;
        }
        let mut limits = wgpu::Limits::default();
        limits.max_storage_buffer_binding_size = adapter.limits().max_storage_buffer_binding_size;
        limits.max_buffer_size = adapter.limits().max_buffer_size;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("wbs-gpu"),
            required_limits: limits,
            ..Default::default()
        }))
        .ok()?;
        let pipe = |label: &str, src: &str| {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(label), source: wgpu::ShaderSource::Wgsl(src.into()) });
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: None,
                module: &module,
                entry_point: Some("main"),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let mix = pipe("mix", include_str!("mix.wgsl"));
        let stft = pipe("stft", include_str!("stft.wgsl"));
        let meter = pipe("meter", include_str!("meter.wgsl"));
        Some(Gpu { name: format!("{} ({:?}, driver {} {})", info.name, info.backend, info.driver, info.driver_info), device, queue, mix, stft, meter })
    }

    fn storage(&self, label: &str, bytes: u64, read_write: bool) -> wgpu::Buffer {
        let mut usage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST;
        if read_write {
            usage |= wgpu::BufferUsages::COPY_SRC;
        }
        self.device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: bytes.max(4), usage, mapped_at_creation: false })
    }

    fn uniform(&self, v: [u32; 4]) -> wgpu::Buffer {
        self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("dims"),
            contents: bytemuck::cast_slice(&v),
            usage: wgpu::BufferUsages::UNIFORM,
        })
    }

    fn out(&self, label: &str, floats: usize) -> Out {
        let bytes = (floats * 4) as u64;
        let read = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: bytes.max(4),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Out { buf: self.storage(label, bytes, true), read, bytes }
    }

    fn bind(&self, pipe: &wgpu::ComputePipeline, bufs: &[&wgpu::Buffer]) -> wgpu::BindGroup {
        let entries: Vec<wgpu::BindGroupEntry> =
            bufs.iter().enumerate().map(|(i, b)| wgpu::BindGroupEntry { binding: i as u32, resource: b.as_entire_binding() }).collect();
        self.device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &pipe.get_bind_group_layout(0), entries: &entries })
    }

    /// One round trip: upload `input` into `dst` (if any), dispatch `groups` of `pipe`, read `out` back into `result`
    /// (if any), and wait for the GPU.
    #[allow(clippy::too_many_arguments)]
    fn round_trip(
        &self,
        pipe: &wgpu::ComputePipeline,
        bind: &wgpu::BindGroup,
        groups: (u32, u32),
        input: Option<(&wgpu::Buffer, &[f32])>,
        out: &Out,
        result: Option<&mut [f32]>,
    ) {
        if let Some((dst, data)) = input {
            self.queue.write_buffer(dst, 0, bytemuck::cast_slice(data));
        }
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(pipe);
            pass.set_bind_group(0, bind, &[]);
            pass.dispatch_workgroups(groups.0, groups.1, 1);
        }
        if result.is_some() {
            enc.copy_buffer_to_buffer(&out.buf, 0, &out.read, 0, out.bytes);
        }
        let index = self.queue.submit([enc.finish()]);
        match result {
            Some(result) => {
                let slice = out.read.slice(..out.bytes);
                slice.map_async(wgpu::MapMode::Read, |r| r.expect("map the read-back buffer"));
                self.device.poll(wgpu::PollType::Wait { submission_index: index.clone(), timeout: None }).expect("GPU wait");
                {
                    let view = slice.get_mapped_range().expect("mapped");
                    result.copy_from_slice(&bytemuck::cast_slice::<u8, f32>(&view)[..result.len()]);
                }
                out.read.unmap();
            }
            None => {
                self.device.poll(wgpu::PollType::Wait { submission_index: index.clone(), timeout: None }).expect("GPU wait");
            }
        }
    }
}

/// The mix matrix for `n` inputs, `m` outputs and blocks of `t` samples.
pub struct MixPlan<'a> {
    gpu: &'a Gpu,
    pub n: usize,
    pub m: usize,
    pub t: usize,
    g: wgpu::Buffer,
    x: wgpu::Buffer,
    y: Out,
    bind: wgpu::BindGroup,
}

impl<'a> MixPlan<'a> {
    /// Makes the buffers for one size. Why: see the file comment.
    pub fn new(gpu: &'a Gpu, n: usize, m: usize, t: usize) -> MixPlan<'a> {
        let dims = gpu.uniform([n as u32, m as u32, t as u32, 0]);
        let g = gpu.storage("g", (n * m * 4) as u64, false);
        let x = gpu.storage("x", (n * t * 4) as u64, false);
        let y = gpu.out("y", m * t);
        let bind = gpu.bind(&gpu.mix, &[&dims, &g, &x, &y.buf]);
        MixPlan { gpu, n, m, t, g, x, y, bind }
    }

    /// Sets the gains (`g[o * n + i]`). Why: gains change seldom; they stay on the GPU between blocks.
    pub fn set_gains(&self, g: &[f32]) {
        self.gpu.queue.write_buffer(&self.g, 0, bytemuck::cast_slice(&g[..self.n * self.m]));
    }

    fn groups(&self) -> (u32, u32) {
        (self.t.div_ceil(16) as u32, self.m.div_ceil(16) as u32)
    }

    /// Mixes one block: `x` (n × t) in, `y` (m × t) out, transfer included.
    pub fn run(&self, x: &[f32], y: &mut [f32]) {
        self.gpu.round_trip(&self.gpu.mix, &self.bind, self.groups(), Some((&self.x, &x[..self.n * self.t])), &self.y, Some(&mut y[..self.m * self.t]));
    }

    /// The dispatch and the wait only. Why: the bench separates the work from the transfer.
    pub fn run_resident(&self) {
        self.gpu.round_trip(&self.gpu.mix, &self.bind, self.groups(), None, &self.y, None);
    }
}

/// STFT magnitudes of `c` channels with `frames` frames each (input `FRAME + HOP × (frames − 1)` samples a channel).
pub struct StftPlan<'a> {
    gpu: &'a Gpu,
    pub c: usize,
    pub frames: usize,
    pub len: usize,
    x: wgpu::Buffer,
    mag: Out,
    bind: wgpu::BindGroup,
}

impl<'a> StftPlan<'a> {
    /// Makes the buffers for one size and uploads the window. Why: see the file comment.
    pub fn new(gpu: &'a Gpu, c: usize, frames: usize) -> StftPlan<'a> {
        let len = FRAME + HOP * (frames - 1);
        let dims = gpu.uniform([len as u32, frames as u32, HOP as u32, 0]);
        let x = gpu.storage("x", (c * len * 4) as u64, false);
        let win = gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("hann"),
            contents: bytemuck::cast_slice(&crate::cpu::hann()),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let mag = gpu.out("mag", c * frames * BINS);
        let bind = gpu.bind(&gpu.stft, &[&dims, &x, &win, &mag.buf]);
        StftPlan { gpu, c, frames, len, x, mag, bind }
    }

    fn groups(&self) -> (u32, u32) {
        let jobs = (self.c * self.frames) as u32;
        (jobs.min(32768), jobs.div_ceil(32768))
    }

    /// Transforms one batch: `x` (c × len) in, `mag` (c × frames × BINS) out, transfer included.
    pub fn run(&self, x: &[f32], mag: &mut [f32]) {
        self.gpu.round_trip(&self.gpu.stft, &self.bind, self.groups(), Some((&self.x, &x[..self.c * self.len])), &self.mag, Some(&mut mag[..self.c * self.frames * BINS]));
    }

    /// The dispatch and the wait only.
    pub fn run_resident(&self) {
        self.gpu.round_trip(&self.gpu.stft, &self.bind, self.groups(), None, &self.mag, None);
    }
}

/// K-weighted meters of `c` channels, blocks of `t` samples; the filter state stays on the GPU.
pub struct MeterPlan<'a> {
    gpu: &'a Gpu,
    pub c: usize,
    pub t: usize,
    x: wgpu::Buffer,
    out: Out,
    bind: wgpu::BindGroup,
}

impl<'a> MeterPlan<'a> {
    /// Makes the buffers for one size at `fs` Hz, the filter state at zero.
    pub fn new(gpu: &'a Gpu, c: usize, t: usize, fs: f64) -> MeterPlan<'a> {
        let dims = gpu.uniform([c as u32, t as u32, 0, 0]);
        let k = gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("k"),
            contents: bytemuck::cast_slice(&crate::k_weighting(fs)),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let x = gpu.storage("x", (c * t * 4) as u64, false);
        let z = gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("z"),
            contents: bytemuck::cast_slice(&vec![0f32; 4 * c]),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let out = gpu.out("out", 2 * c);
        let bind = gpu.bind(&gpu.meter, &[&dims, &k, &x, &z, &out.buf]);
        MeterPlan { gpu, c, t, x, out, bind }
    }

    fn groups(&self) -> (u32, u32) {
        (self.c.div_ceil(64) as u32, 1)
    }

    /// Meters one block: `x` (c × t) in, `out` (2 × c: Σy², peak) out, transfer included.
    pub fn run(&self, x: &[f32], out: &mut [f32]) {
        self.gpu.round_trip(&self.gpu.meter, &self.bind, self.groups(), Some((&self.x, &x[..self.c * self.t])), &self.out, Some(&mut out[..2 * self.c]));
    }

    /// The dispatch and the wait only.
    pub fn run_resident(&self) {
        self.gpu.round_trip(&self.gpu.meter, &self.bind, self.groups(), None, &self.out, None);
    }
}
