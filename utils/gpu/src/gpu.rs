// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The three kernels on the GPU (Graphics Processing Unit) through wgpu (Vulkan on Linux and Windows, Metal on macOS, DX12 on Windows).
//!
//! Each kernel has a plan: the buffers for one size, made once. `run` is one round trip: upload the block, dispatch,
//! copy the result to a read-back buffer, wait, read. `run_resident` is the dispatch and the wait only (the data
//! already on the GPU), so that the bench can tell the transfer from the work.
//!
//! Why plans: a buffer made on each block would cost more than the work. A real host keeps them, as the Tap keeps
//! its mix buffers (docs/ELASTIC-DSP.md (DSP (Digital Signal Processing)) R4).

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
    buffer: wgpu::Buffer,
    read: wgpu::Buffer,
    bytes: u64,
}

impl Gpu {
    /// Opens the high-performance adapter (a discrete GPU before an integrated one) or gives None.
    ///
    /// Why None and not an error: a host without a GPU or a driver runs the CPU (Central Processing Unit) kernels (`crate::cpu`).
    pub fn new() -> Option<Gpu> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            ..Default::default()
        }))
        .ok()?;
        let adapter_information = adapter.get_info();
        if adapter_information.device_type == wgpu::DeviceType::Cpu {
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
        let pipeline = |label: &str, source: &str| {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(label), source: wgpu::ShaderSource::Wgsl(source.into()) });
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: None,
                module: &module,
                entry_point: Some("main"),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let mix = pipeline("mix", include_str!("mix.wgsl"));
        let stft = pipeline("stft", include_str!("stft.wgsl"));
        let meter = pipeline("meter", include_str!("meter.wgsl"));
        let grain = pipeline("grain", include_str!("grain.wgsl"));
        Some(Gpu { name: format!(
                "{} ({:?}, driver {} {})",
                adapter_information.name, adapter_information.backend, adapter_information.driver, adapter_information.driver_info
            ), device, queue, mix, stft, meter, grain })
    }

    fn storage(&self, label: &str, bytes: u64, read_write: bool) -> wgpu::Buffer {
        let mut usage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST;
        if read_write {
            usage |= wgpu::BufferUsages::COPY_SRC;
        }
        self.device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: bytes.max(4), usage, mapped_at_creation: false })
    }

    fn uniform(&self, dimensions: [u32; 4]) -> wgpu::Buffer {
        self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("dims"),
            contents: bytemuck::cast_slice(&dimensions),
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
        Out { buffer: self.storage(label, bytes, true), read, bytes }
    }

    fn bind(&self, pipeline: &wgpu::ComputePipeline, buffers: &[&wgpu::Buffer]) -> wgpu::BindGroup {
        let entries: Vec<wgpu::BindGroupEntry> = buffers
            .iter()
            .enumerate()
            .map(|(binding, buffer)| wgpu::BindGroupEntry { binding: binding as u32, resource: buffer.as_entire_binding() })
            .collect();
        self.device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &pipeline.get_bind_group_layout(0), entries: &entries })
    }

    /// One round trip: upload `input` into its buffer (if any), dispatch `groups` of `pipeline`, read `out` back into `result`
    /// (if any), and wait for the GPU.
    #[allow(clippy::too_many_arguments)]
    fn round_trip(
        &self,
        pipeline: &wgpu::ComputePipeline,
        bind: &wgpu::BindGroup,
        groups: (u32, u32),
        input: Option<(&wgpu::Buffer, &[f32])>,
        out: &Out,
        result: Option<&mut [f32]>,
    ) {
        if let Some((destination, data)) = input {
            self.queue.write_buffer(destination, 0, bytemuck::cast_slice(data));
        }
        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, bind, &[]);
            pass.dispatch_workgroups(groups.0, groups.1, 1);
        }
        if result.is_some() {
            encoder.copy_buffer_to_buffer(&out.buffer, 0, &out.read, 0, out.bytes);
        }
        let index = self.queue.submit([encoder.finish()]);
        match result {
            Some(result) => {
                let slice = out.read.slice(..out.bytes);
                slice.map_async(wgpu::MapMode::Read, |mapped| mapped.expect("map the read-back buffer"));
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

/// The mix matrix for `input_count` inputs, `output_count` outputs and blocks of `block_samples` samples.
pub struct MixPlan<'a> {
    gpu: &'a Gpu,
    pub input_count: usize,
    pub output_count: usize,
    pub block_samples: usize,
    gains: wgpu::Buffer,
    inputs: wgpu::Buffer,
    outputs: Out,
    bind: wgpu::BindGroup,
}

impl<'a> MixPlan<'a> {
    /// Makes the buffers for one size. Why: see the file comment.
    pub fn new(gpu: &'a Gpu, input_count: usize, output_count: usize, block_samples: usize) -> MixPlan<'a> {
        let dimensions = gpu.uniform([input_count as u32, output_count as u32, block_samples as u32, 0]);
        let gains = gpu.storage("g", (input_count * output_count * 4) as u64, false);
        let inputs = gpu.storage("x", (input_count * block_samples * 4) as u64, false);
        let outputs = gpu.out("y", output_count * block_samples);
        let bind = gpu.bind(&gpu.mix, &[&dimensions, &gains, &inputs, &outputs.buffer]);
        MixPlan { gpu, input_count, output_count, block_samples, gains, inputs, outputs, bind }
    }

    /// Sets the gains (`gains[output * input_count + input]`). Why: gains change seldom; they stay on the GPU between
    /// blocks.
    pub fn set_gains(&self, gains: &[f32]) {
        self.gpu.queue.write_buffer(&self.gains, 0, bytemuck::cast_slice(&gains[..self.input_count * self.output_count]));
    }

    fn groups(&self) -> (u32, u32) {
        (self.block_samples.div_ceil(16) as u32, self.output_count.div_ceil(16) as u32)
    }

    /// Mixes one block: `inputs` (input count × block samples) in, `outputs` (output count × block samples) out,
    /// transfer included.
    pub fn run(&self, inputs: &[f32], outputs: &mut [f32]) {
        self.gpu.round_trip(
            &self.gpu.mix,
            &self.bind,
            self.groups(),
            Some((&self.inputs, &inputs[..self.input_count * self.block_samples])),
            &self.outputs,
            Some(&mut outputs[..self.output_count * self.block_samples]),
        );
    }

    /// The dispatch and the wait only. Why: the bench separates the work from the transfer.
    pub fn run_resident(&self) {
        self.gpu.round_trip(&self.gpu.mix, &self.bind, self.groups(), None, &self.outputs, None);
    }
}

/// STFT (Short-Time Fourier Transform) magnitudes of `channel_count` channels with `frames` frames each (input
/// `FRAME + HOP × (frames − 1)` samples a channel).
pub struct StftPlan<'a> {
    gpu: &'a Gpu,
    pub channel_count: usize,
    pub frames: usize,
    pub length: usize,
    samples: wgpu::Buffer,
    magnitudes: Out,
    bind: wgpu::BindGroup,
}

impl<'a> StftPlan<'a> {
    /// Makes the buffers for one size and uploads the window. Why: see the file comment.
    pub fn new(gpu: &'a Gpu, channel_count: usize, frames: usize) -> StftPlan<'a> {
        let length = FRAME + HOP * (frames - 1);
        let dimensions = gpu.uniform([length as u32, frames as u32, HOP as u32, 0]);
        let samples = gpu.storage("x", (channel_count * length * 4) as u64, false);
        let window = gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("hann"),
            contents: bytemuck::cast_slice(&crate::cpu::hann()),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let magnitudes = gpu.out("mag", channel_count * frames * BINS);
        let bind = gpu.bind(&gpu.stft, &[&dimensions, &samples, &window, &magnitudes.buffer]);
        StftPlan { gpu, channel_count, frames, length, samples, magnitudes, bind }
    }

    fn groups(&self) -> (u32, u32) {
        let jobs = (self.channel_count * self.frames) as u32;
        (jobs.min(32768), jobs.div_ceil(32768))
    }

    /// Transforms one batch: `samples` (channel count × length) in, `magnitudes` (channel count × frames × BINS) out,
    /// transfer included.
    pub fn run(&self, samples: &[f32], magnitudes: &mut [f32]) {
        self.gpu.round_trip(
            &self.gpu.stft,
            &self.bind,
            self.groups(),
            Some((&self.samples, &samples[..self.channel_count * self.length])),
            &self.magnitudes,
            Some(&mut magnitudes[..self.channel_count * self.frames * BINS]),
        );
    }

    /// The dispatch and the wait only.
    pub fn run_resident(&self) {
        self.gpu.round_trip(&self.gpu.stft, &self.bind, self.groups(), None, &self.magnitudes, None);
    }
}

/// K-weighted meters of `channel_count` channels, blocks of `block_samples` samples; the filter state stays on the GPU.
pub struct MeterPlan<'a> {
    gpu: &'a Gpu,
    pub channel_count: usize,
    pub block_samples: usize,
    samples: wgpu::Buffer,
    out: Out,
    bind: wgpu::BindGroup,
}

impl<'a> MeterPlan<'a> {
    /// Makes the buffers for one size at `sample_rate` hertz, the filter state at zero.
    pub fn new(gpu: &'a Gpu, channel_count: usize, block_samples: usize, sample_rate: f64) -> MeterPlan<'a> {
        let dimensions = gpu.uniform([channel_count as u32, block_samples as u32, 0, 0]);
        let coefficients = gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("k"),
            contents: bytemuck::cast_slice(&crate::loudness_weighting(sample_rate)),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let samples = gpu.storage("x", (channel_count * block_samples * 4) as u64, false);
        let filter_state = gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("z"),
            contents: bytemuck::cast_slice(&vec![0f32; 4 * channel_count]),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let out = gpu.out("out", 2 * channel_count);
        let bind = gpu.bind(&gpu.meter, &[&dimensions, &coefficients, &samples, &filter_state, &out.buffer]);
        MeterPlan { gpu, channel_count, block_samples, samples, out, bind }
    }

    fn groups(&self) -> (u32, u32) {
        (self.channel_count.div_ceil(64) as u32, 1)
    }

    /// Meters one block: `samples` (channel count × block samples) in, `out` (2 × channel count: Σy², peak) out,
    /// transfer included.
    pub fn run(&self, samples: &[f32], out: &mut [f32]) {
        self.gpu.round_trip(
            &self.gpu.meter,
            &self.bind,
            self.groups(),
            Some((&self.samples, &samples[..self.channel_count * self.block_samples])),
            &self.out,
            Some(&mut out[..2 * self.channel_count]),
        );
    }

    /// The dispatch and the wait only.
    pub fn run_resident(&self) {
        self.gpu.round_trip(&self.gpu.meter, &self.bind, self.groups(), None, &self.out, None);
    }
}

/// Rounds `bytes` up to the storage offset alignment (256, the largest any backend asks).
fn align256(bytes: u64) -> u64 {
    bytes.div_ceil(256) * 256
}

/// One grain of many flows on the GPU: `meter_channels` meter channels (a slot of SLOT samples each, with its own count
/// of new samples) and `spectrum_windows` spectrum windows of FRAME samples, uploaded together and run in one
/// submission.
///
/// One buffer holds the whole grain: `[lengths: meter channels × u32, padded to 256 bytes][meter slots: meter channels
/// × SLOT][windows: spectrum windows × FRAME]`.
/// The worker writes it straight into a mapped staging buffer (`GrainSink`), so each sample is copied once on the
/// CPU: from the flow's ring into the staging memory. Then one copy to the GPU, the grain meter (grain.wgsl) and the
/// STFT (stft.wgsl, one frame a window) over ranges of that one buffer, one read-back of the meters and the
/// magnitudes, one wait.
///
/// Why: GPU audit R.1 (the spectrolith): one upload a grain for all the flows, the meters and the spectra back as
/// data. The filter state of each channel stays on the GPU between grains.
pub struct GrainPlan<'a> {
    gpu: &'a Gpu,
    pub meter_channels: usize,
    pub spectrum_windows: usize,
    total: u64,
    meter_offset: u64,
    window_offset: u64,
    grain: wgpu::Buffer,
    staging: wgpu::Buffer,
    staged: Arc<AtomicBool>,
    meters: wgpu::Buffer,
    magnitudes: wgpu::Buffer,
    read: wgpu::Buffer,
    bind_meter: wgpu::BindGroup,
    bind_stft: Option<wgpu::BindGroup>,
}

/// The grain's staging memory as a `GrainSink`. Why: the worker fills the GPU path and the CPU path the same way.
struct Staged<'view> {
    view: &'view mut wgpu::BufferViewMut,
    meter_offset: usize,
    window_offset: usize,
}

impl GrainSink for Staged<'_> {
    fn set_length(&mut self, channel: usize, sample_count: usize) {
        self.view.slice(channel * 4..channel * 4 + 4).copy_from_slice(&(sample_count.min(SLOT) as u32).to_le_bytes());
    }
    fn meter(&mut self, channel: usize, at: usize, samples: &[f32]) {
        let start = self.meter_offset + (channel * SLOT + at) * 4;
        self.view.slice(start..start + samples.len() * 4).copy_from_slice(bytemuck::cast_slice(samples));
    }
    fn window(&mut self, window_index: usize, at: usize, samples: &[f32]) {
        let start = self.window_offset + (window_index * FRAME + at) * 4;
        self.view.slice(start..start + samples.len() * 4).copy_from_slice(bytemuck::cast_slice(samples));
    }
}

impl<'a> GrainPlan<'a> {
    /// Makes the buffers for `meter_channels` (≥ 1) meter channels and `spectrum_windows` windows at `sample_rate`
    /// hertz, the filter state at zero.
    pub fn new(gpu: &'a Gpu, meter_channels: usize, spectrum_windows: usize, sample_rate: f64) -> GrainPlan<'a> {
        assert!(meter_channels >= 1, "a grain meters one channel or more");
        let meter_offset = align256((meter_channels * 4) as u64);
        let window_offset = meter_offset + (meter_channels * SLOT * 4) as u64;
        let total = window_offset + (spectrum_windows * FRAME * 4) as u64;
        let grain = gpu.device.create_buffer(&wgpu::BufferDescriptor {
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
        let coefficients = gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("k"),
            contents: bytemuck::cast_slice(&crate::loudness_weighting(sample_rate)),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let filter_state = gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("z"),
            contents: bytemuck::cast_slice(&vec![0f32; 4 * meter_channels]),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let true_peak = gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("tp"),
            contents: bytemuck::cast_slice(&vec![0f32; crate::TRUE_PEAK_STATE * meter_channels]),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let meters = gpu.storage("meters", (crate::METER * meter_channels * 4) as u64, true);
        let magnitudes = gpu.storage("mags", (spectrum_windows * BINS * 4) as u64, true);
        let read = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("grain read"),
            size: ((crate::METER * meter_channels + spectrum_windows * BINS) * 4) as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let range = |offset: u64, size: u64| wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &grain, offset, size: wgpu::BufferSize::new(size) });
        let dimensions = gpu.uniform([meter_channels as u32, SLOT as u32, 0, 0]);
        let bind_meter = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("grain meter"),
            layout: &gpu.grain.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: dimensions.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: coefficients.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: range(meter_offset, (meter_channels * SLOT * 4) as u64) },
                wgpu::BindGroupEntry { binding: 3, resource: range(0, (meter_channels * 4) as u64) },
                wgpu::BindGroupEntry { binding: 4, resource: filter_state.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 5, resource: meters.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 6, resource: true_peak.as_entire_binding() },
            ],
        });
        let bind_stft = (spectrum_windows > 0).then(|| {
            let stft_dimensions = gpu.uniform([FRAME as u32, 1, HOP as u32, 0]);
            let window = gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("hann"),
                contents: bytemuck::cast_slice(&crate::cpu::hann()),
                usage: wgpu::BufferUsages::STORAGE,
            });
            gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("grain stft"),
                layout: &gpu.stft.get_bind_group_layout(0),
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: stft_dimensions.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: range(window_offset, (spectrum_windows * FRAME * 4) as u64) },
                    wgpu::BindGroupEntry { binding: 2, resource: window.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 3, resource: magnitudes.as_entire_binding() },
                ],
            })
        });
        GrainPlan {
            gpu,
            meter_channels,
            spectrum_windows,
            total,
            meter_offset,
            window_offset,
            grain,
            staging,
            staged: Arc::new(AtomicBool::new(true)),
            meters,
            magnitudes,
            read,
            bind_meter,
            bind_stft,
        }
    }

    /// Fills the grain through `fill` (straight into the staging memory), runs it, and reads `meters` (METER × meter
    /// channels: Σy², sample peak, true peak) and `magnitudes` (spectrum windows × BINS) back. One upload, one
    /// submission, one wait.
    pub fn run(&mut self, fill: impl FnOnce(&mut dyn GrainSink), meters: &mut [f32], magnitudes: &mut [f32]) {
        // the staging buffer is mapped again after the last grain's copy (at the end of the last run)
        while !self.staged.load(Ordering::Acquire) {
            self.gpu.device.poll(wgpu::PollType::Wait { submission_index: Default::default(), timeout: None }).expect("GPU wait");
        }
        {
            let mut view = self.staging.slice(..).get_mapped_range_mut().expect("the staging buffer is mapped");
            view.slice(..self.meter_channels * 4).fill(0);
            fill(&mut Staged { view: &mut view, meter_offset: self.meter_offset as usize, window_offset: self.window_offset as usize });
        }
        self.staging.unmap();
        self.staged.store(false, Ordering::Release);
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(&self.staging, 0, &self.grain, 0, self.total);
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.gpu.grain);
            pass.set_bind_group(0, &self.bind_meter, &[]);
            pass.dispatch_workgroups(self.meter_channels.div_ceil(64) as u32, 1, 1);
            if let Some(bind_stft) = &self.bind_stft {
                let jobs = self.spectrum_windows as u32;
                pass.set_pipeline(&self.gpu.stft);
                pass.set_bind_group(0, bind_stft, &[]);
                pass.dispatch_workgroups(jobs.min(32768), jobs.div_ceil(32768), 1);
            }
        }
        let meter_bytes = (crate::METER * self.meter_channels * 4) as u64;
        encoder.copy_buffer_to_buffer(&self.meters, 0, &self.read, 0, meter_bytes);
        if self.spectrum_windows > 0 {
            encoder.copy_buffer_to_buffer(&self.magnitudes, 0, &self.read, meter_bytes, (self.spectrum_windows * BINS * 4) as u64);
        }
        let index = self.gpu.queue.submit([encoder.finish()]);
        let slice = self.read.slice(..);
        slice.map_async(wgpu::MapMode::Read, |mapped| mapped.expect("map the read-back buffer"));
        let staged = self.staged.clone();
        self.staging.slice(..).map_async(wgpu::MapMode::Write, move |mapped| {
            mapped.expect("map the staging buffer");
            staged.store(true, Ordering::Release);
        });
        self.gpu.device.poll(wgpu::PollType::Wait { submission_index: index, timeout: None }).expect("GPU wait");
        {
            let view = slice.get_mapped_range().expect("mapped");
            let all: &[f32] = bytemuck::cast_slice(&view);
            let meter_values = crate::METER * self.meter_channels;
            meters[..meter_values].copy_from_slice(&all[..meter_values]);
            magnitudes[..self.spectrum_windows * BINS].copy_from_slice(&all[meter_values..meter_values + self.spectrum_windows * BINS]);
        }
        self.read.unmap();
    }
}
