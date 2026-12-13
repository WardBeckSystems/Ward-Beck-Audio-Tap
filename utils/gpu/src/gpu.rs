// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The three kernels on the GPU through wgpu (Vulkan on Linux and Windows, Metal on macOS, DX12 on Windows).
//!
//! Each kernel has a plan: the buffers for one size, made once. `run` is one round trip: upload the block, dispatch,
//! copy the result to a read-back buffer, wait, read. `run_resident` is the dispatch and the wait only (the data
//! already on the GPU), so that the bench can tell the transfer from the work.
//!
//! Why plans: a buffer made on each block would cost more than the work. A real host keeps them, as the Tap keeps
//! its mix buffers (docs/ELASTIC-DSP.md R4).

use crate::{GrainSink, BINS, FRAME, HOP, SLOT};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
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
    grain: wgpu::ComputePipeline,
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
        let grain = pipe("grain", include_str!("grain.wgsl"));
        Some(Gpu { name: format!("{} ({:?}, driver {} {})", info.name, info.backend, info.driver, info.driver_info), device, queue, mix, stft, meter, grain })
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

/// Rounds `n` bytes up to the storage offset alignment (256, the largest any backend asks).
fn align256(n: u64) -> u64 {
    n.div_ceil(256) * 256
}

/// One grain of many flows on the GPU: `c` meter channels (a slot of SLOT samples each, with its own count of new
/// samples) and `s` spectrum windows of FRAME samples, uploaded together and run in one submission.
///
/// One buffer holds the whole grain: `[lens: c × u32, padded to 256 B][meter slots: c × SLOT][windows: s × FRAME]`.
/// The worker writes it straight into a mapped staging buffer (`GrainSink`), so each sample is copied once on the
/// CPU: from the flow's ring into the staging memory. Then one copy to the GPU, the grain meter (grain.wgsl) and the
/// STFT (stft.wgsl, one frame a window) over ranges of that one buffer, one read-back of the meters and the
/// magnitudes, one wait.
///
/// Why: GPU audit R.1 (the spectrolith): one upload a grain for all the flows, the meters and the spectra back as
/// data. The filter state of each channel stays on the GPU between grains.
pub struct GrainPlan<'a> {
    gpu: &'a Gpu,
    pub c: usize,
    pub s: usize,
    total: u64,
    meter_off: u64,
    win_off: u64,
    x: wgpu::Buffer,
    staging: wgpu::Buffer,
    staged: Arc<AtomicBool>,
    meters: wgpu::Buffer,
    mags: wgpu::Buffer,
    read: wgpu::Buffer,
    bind_meter: wgpu::BindGroup,
    bind_stft: Option<wgpu::BindGroup>,
}

/// The grain's staging memory as a `GrainSink`. Why: the worker fills the GPU path and the CPU path the same way.
struct Staged<'v> {
    view: &'v mut wgpu::BufferViewMut,
    meter_off: usize,
    win_off: usize,
}

impl GrainSink for Staged<'_> {
    fn set_len(&mut self, ch: usize, n: usize) {
        self.view.slice(ch * 4..ch * 4 + 4).copy_from_slice(&(n.min(SLOT) as u32).to_le_bytes());
    }
    fn meter(&mut self, ch: usize, at: usize, x: &[f32]) {
        let a = self.meter_off + (ch * SLOT + at) * 4;
        self.view.slice(a..a + x.len() * 4).copy_from_slice(bytemuck::cast_slice(x));
    }
    fn window(&mut self, j: usize, at: usize, x: &[f32]) {
        let a = self.win_off + (j * FRAME + at) * 4;
        self.view.slice(a..a + x.len() * 4).copy_from_slice(bytemuck::cast_slice(x));
    }
}

impl<'a> GrainPlan<'a> {
    /// Makes the buffers for `c` (≥ 1) meter channels and `s` windows at `fs` Hz, the filter state at zero.
    pub fn new(gpu: &'a Gpu, c: usize, s: usize, fs: f64) -> GrainPlan<'a> {
        assert!(c >= 1, "a grain meters one channel or more");
        let meter_off = align256((c * 4) as u64);
        let win_off = meter_off + (c * SLOT * 4) as u64;
        let total = win_off + (s * FRAME * 4) as u64;
        let x = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("grain"),
            size: total,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let staging = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("grain staging"),
            size: total,
            usage: wgpu::BufferUsages::MAP_WRITE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: true,
        });
        let k = gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("k"),
            contents: bytemuck::cast_slice(&crate::k_weighting(fs)),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let z = gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("z"),
            contents: bytemuck::cast_slice(&vec![0f32; 4 * c]),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let tp = gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("tp"),
            contents: bytemuck::cast_slice(&vec![0f32; crate::TP_STATE * c]),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let meters = gpu.storage("meters", (crate::METER * c * 4) as u64, true);
        let mags = gpu.storage("mags", (s * BINS * 4) as u64, true);
        let read = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("grain read"),
            size: ((crate::METER * c + s * BINS) * 4) as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let range = |off: u64, size: u64| wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &x, offset: off, size: wgpu::BufferSize::new(size) });
        let dims = gpu.uniform([c as u32, SLOT as u32, 0, 0]);
        let bind_meter = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("grain meter"),
            layout: &gpu.grain.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: dims.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: k.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: range(meter_off, (c * SLOT * 4) as u64) },
                wgpu::BindGroupEntry { binding: 3, resource: range(0, (c * 4) as u64) },
                wgpu::BindGroupEntry { binding: 4, resource: z.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 5, resource: meters.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 6, resource: tp.as_entire_binding() },
            ],
        });
        let bind_stft = (s > 0).then(|| {
            let sd = gpu.uniform([FRAME as u32, 1, HOP as u32, 0]);
            let win = gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("hann"),
                contents: bytemuck::cast_slice(&crate::cpu::hann()),
                usage: wgpu::BufferUsages::STORAGE,
            });
            gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("grain stft"),
                layout: &gpu.stft.get_bind_group_layout(0),
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: sd.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: range(win_off, (s * FRAME * 4) as u64) },
                    wgpu::BindGroupEntry { binding: 2, resource: win.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 3, resource: mags.as_entire_binding() },
                ],
            })
        });
        GrainPlan { gpu, c, s, total, meter_off, win_off, x, staging, staged: Arc::new(AtomicBool::new(true)), meters, mags, read, bind_meter, bind_stft }
    }

    /// Fills the grain through `fill` (straight into the staging memory), runs it, and reads `meters` (METER × c: Σy²,
    /// sample peak, true peak) and `mags` (s × BINS) back. One upload, one submission, one wait.
    pub fn run(&mut self, fill: impl FnOnce(&mut dyn GrainSink), meters: &mut [f32], mags: &mut [f32]) {
        // the staging buffer is mapped again after the last grain's copy (at the end of the last run)
        while !self.staged.load(Ordering::Acquire) {
            self.gpu.device.poll(wgpu::PollType::Wait { submission_index: Default::default(), timeout: None }).expect("GPU wait");
        }
        {
            let mut view = self.staging.slice(..).get_mapped_range_mut().expect("the staging buffer is mapped");
            view.slice(..self.c * 4).fill(0);
            fill(&mut Staged { view: &mut view, meter_off: self.meter_off as usize, win_off: self.win_off as usize });
        }
        self.staging.unmap();
        self.staged.store(false, Ordering::Release);
        let mut enc = self.gpu.device.create_command_encoder(&Default::default());
        enc.copy_buffer_to_buffer(&self.staging, 0, &self.x, 0, self.total);
        {
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.gpu.grain);
            pass.set_bind_group(0, &self.bind_meter, &[]);
            pass.dispatch_workgroups(self.c.div_ceil(64) as u32, 1, 1);
            if let Some(b) = &self.bind_stft {
                let jobs = self.s as u32;
                pass.set_pipeline(&self.gpu.stft);
                pass.set_bind_group(0, b, &[]);
                pass.dispatch_workgroups(jobs.min(32768), jobs.div_ceil(32768), 1);
            }
        }
        let mb = (crate::METER * self.c * 4) as u64;
        enc.copy_buffer_to_buffer(&self.meters, 0, &self.read, 0, mb);
        if self.s > 0 {
            enc.copy_buffer_to_buffer(&self.mags, 0, &self.read, mb, (self.s * BINS * 4) as u64);
        }
        let index = self.gpu.queue.submit([enc.finish()]);
        let slice = self.read.slice(..);
        slice.map_async(wgpu::MapMode::Read, |r| r.expect("map the read-back buffer"));
        let staged = self.staged.clone();
        self.staging.slice(..).map_async(wgpu::MapMode::Write, move |r| {
            r.expect("map the staging buffer");
            staged.store(true, Ordering::Release);
        });
        self.gpu.device.poll(wgpu::PollType::Wait { submission_index: index, timeout: None }).expect("GPU wait");
        {
            let view = slice.get_mapped_range().expect("mapped");
            let all: &[f32] = bytemuck::cast_slice(&view);
            let mc = crate::METER * self.c;
            meters[..mc].copy_from_slice(&all[..mc]);
            mags[..self.s * BINS].copy_from_slice(&all[mc..mc + self.s * BINS]);
        }
        self.read.unmap();
    }
}
