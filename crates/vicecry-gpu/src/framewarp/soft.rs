//! The layer's own late warp: a rotation-only warp of a presented picture
//! toward the newest latched look input, recorded at present time.
//!
//! NVIDIA's Reflex 2 Frame Warp ([`super::record_warp`]) needs
//! `nvngx_latewarp.dll` and a Reflex 2 card; this pass stands in where that
//! is not available. The same prediction ([`super::predicted_turn`]) is
//! turned into a target view and the exact clip-to-clip projection between
//! the rendered picture and that target view is applied per pixel, the way
//! [`super::field`] does for the NGX distortion field. Recorded before the
//! interface planes and the panel go over the picture, so the HUD stays put.
//!
//! The warp is bounded by the prediction's angle budget (`MAX_DEG_BITS`),
//! smoothing included, so a mispredicted turn is small by construction.

use std::collections::HashMap;
use std::mem::ManuallyDrop;

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::s;

use windows::core::Interface;

use super::{uav_compatible_format, transition, View, WarpWork};
use crate::host::Host;

fn held<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

// One matrix maps the target view's clip space to the rendered picture's
// (where a target pixel's content is in the picture): exactly the
// `target_to_rendered` of the NGX field, without its second matrix (nothing
// reads this warp backwards here).
const SOURCE: &str = r#"
cbuffer Turn : register(b0) {
    row_major float4x4 rendered_from_target;
    uint2 size;
    uint2 padding;
};
Texture2D<float4> colorIn : register(t0);
RWTexture2D<float4> colorOut : register(u0);

// The source on either side never leaves the picture's extent: the warp
// reflects at the edges instead of repeating the last row or column.
int2 mirrorPixel(int2 p, int2 size) {
    return min(max(p, -1 - p), 2 * size - 1 - p);
}

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (id.x >= size.x || id.y >= size.y) return;
    float2 uv = (float2(id.xy) + 0.5) / float2(size);
    float4 clip = float4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    float4 source = mul(clip, rendered_from_target);
    float2 sourceUv = (source.xy / source.w) * float2(0.5, -0.5) + 0.5;
    float2 sourcePixel = clamp(sourceUv, 0.0, 1.0) * float2(size) - 0.5;
    int2 at = int2(round(sourcePixel));
    colorOut[id.xy] = colorIn.Load(int3(mirrorPixel(at, size), 0));
}
"#;

#[repr(C)]
struct Constants {
    rendered_from_target: [f32; 16],
    size: [u32; 2],
    padding: [u32; 2],
}

const WORDS: u32 = (size_of::<Constants>() / 4) as u32;

/// Rejects a projection whose bottom row could divide by a pole or zero
/// anywhere on the screen, so every pixel of the frame warps consistently.
fn valid(m: &[f32; 16]) -> bool {
    if !m.iter().all(|v| v.is_finite()) {
        return false;
    }
    for x in [-1.0_f32, 1.0] {
        for y in [-1.0_f32, 1.0] {
            let component = |i: usize| x * m[i] + y * m[i + 4] + m[i + 12];
            let w = component(3);
            if !w.is_finite() || w <= 1e-6 {
                return false;
            }
        }
    }
    true
}

/// The engine's pass: pipeline, root signature, descriptor heaps naming the
/// pictures and the UAV output the caller copies into the swap chain's
/// buffer.
struct Pass {
    root: ID3D12RootSignature,
    pipeline: ID3D12PipelineState,
    /// The heap naming the current picture (slot 0, its SRV) and the output
    /// (slot 1, its UAV), keyed by the picture's address.
    heaps: HashMap<usize, ID3D12DescriptorHeap>,
    /// Heaps superseded by a rebuild: kept alive, since lists in flight name
    /// them and D3D12 does not reference-count on the command list. Each is
    /// two descriptors, and one exists per picture a session has shown.
    retired: Vec<ID3D12DescriptorHeap>,
    output: Option<(ID3D12Resource, [u32; 2], DXGI_FORMAT)>,
}

impl Pass {
    fn new(device: &ID3D12Device) -> Result<Self, String> {
        let srv = D3D12_DESCRIPTOR_RANGE {
            RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
            NumDescriptors: 1,
            ..Default::default()
        };
        let uav = D3D12_DESCRIPTOR_RANGE {
            RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_UAV,
            NumDescriptors: 1,
            ..Default::default()
        };
        let table = |range: &D3D12_DESCRIPTOR_RANGE| D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                    NumDescriptorRanges: 1,
                    pDescriptorRanges: range,
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        };
        // SAFETY: the ranges outlive the signature build call.
        let root = crate::host::root_signature_from_params(
            device,
            &[
                crate::host::root_param_constants(0, WORDS),
                table(&srv),
                table(&uav),
            ],
        )
        .map_err(|e| format!("soft warp root signature: {e}"))?;
        let code = crate::host::compile(SOURCE, s!("main"), s!("cs_5_1"))
            .map_err(|e| format!("soft warp shader: {e}"))?;
        let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: ManuallyDrop::new(Some(root.clone())),
            CS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: code.as_ptr().cast(),
                BytecodeLength: code.len(),
            },
            ..Default::default()
        };
        // SAFETY: the shader and signature are live for the call.
        let pipeline = unsafe { device.CreateComputePipelineState(&desc) }
            .map_err(|e| format!("soft warp pipeline: {e}"))?;
        drop(ManuallyDrop::into_inner(desc.pRootSignature));
        Ok(Self { root, pipeline, heaps: HashMap::new(), retired: Vec::new(), output: None })
    }

    /// The output texture of `size`: left in the caller's rest state of its
    /// caller (`COMMON` decays back after every list, and UAV-flagged
    /// textures decay with it), in the UAV-compatible family member of `fmt`
    /// so the swap chain's buffer copies from it.
    fn output_for(&mut self, device: &ID3D12Device, size: [u32; 2], fmt: DXGI_FORMAT) -> Option<ID3D12Resource> {
        if let Some((texture, made, _)) = self.output.as_ref()
            && *made == size
        {
            return Some(texture.clone());
        }
        let props = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(size[0]),
            Height: size[1],
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: uav_compatible_format(fmt),
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        let mut texture: Option<ID3D12Resource> = None;
        // SAFETY: a single-sampled texture in a private heap, written only here.
        unsafe {
            device.CreateCommittedResource(
                &props,
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &mut texture,
            )
        }
        .ok()?;
        let texture = texture?;
        self.output = Some((texture.clone(), size, desc.Format));
        // Every heap binds the output's UAV: rebind against the new texture,
        // keeping the superseded heaps alive for the lists that name them.
        self.retired.extend(self.heaps.drain().map(|(_, heap)| heap));
        Some(texture)
    }

    /// The heap naming `picture` (slot 0, its SRV) and the output (slot 1,
    /// its UAV): made once per picture; rebound wholesale when the output or
    /// the picture size changes.
    fn heap_for(&mut self, device: &ID3D12Device, picture: &ID3D12Resource, fmt: DXGI_FORMAT) -> Option<ID3D12DescriptorHeap> {
        let key = picture.as_raw() as usize;
        if let Some(heap) = self.heaps.get(&key) {
            return Some(heap.clone());
        }
        // A rebuilt pool: the map's superseded entries stay alive for the
        // lists in flight that name them.
        if self.heaps.len() >= 32 {
            self.retired.extend(self.heaps.drain().map(|(_, heap)| heap));
        }
        let heap: ID3D12DescriptorHeap = unsafe {
            device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: 2,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })
        }
        .ok()?;
        let start = unsafe { heap.GetCPUDescriptorHandleForHeapStart() };
        let stride =
            unsafe { device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) };
        let uav_slot = D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: start.ptr + usize::try_from(u64::from(stride)).ok()?,
        };
        let srv_desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: fmt,
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
            Shader4ComponentMapping: 0x1688, // identity swizzle.
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2D: D3D12_TEX2D_SRV::default(),
            },
        };
        // SAFETY: the descriptor heap is shader-visible and written only here;
        // the picture is alive through the caller's `Arc`.
        unsafe { device.CreateShaderResourceView(picture, Some(&srv_desc), start) };
        let (texture, _, out_fmt) = self.output.as_ref()?;
        let uav_desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: *out_fmt,
            ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                Texture2D: D3D12_TEX2D_UAV::default(),
            },
        };
        // SAFETY: as above, for the pass's own output.
        unsafe { device.CreateUnorderedAccessView(texture, None, Some(&uav_desc), uav_slot) };
        self.heaps.insert(key, heap.clone());
        Some(heap)
    }
}

// SAFETY: free-threaded device objects and plain values; touched only under
// the pass's mutex.
unsafe impl Send for Pass {}

static PASS: std::sync::Mutex<Option<Pass>> = std::sync::Mutex::new(None);

/// Records the warp of `picture` (SRV-readable, e.g. the layer's
/// `PICTURE_REST`, and left in it) into a UAV output for the target view
/// `rendered` is warped to by `turn` (radians, `[yaw, pitch]`). The output is
/// left in `COPY_SOURCE` for the caller's copy into the swap chain's buffer;
/// the caller restores it to `COMMON` behind that copy and keeps it alive
/// until the list's fence passes. True: copy `work.output` instead of the
/// picture itself.
pub(crate) fn record(
    host: &Host,
    list: &ID3D12GraphicsCommandList,
    picture: &ID3D12Resource,
    out_size: [u32; 2],
    fmt: DXGI_FORMAT,
    rendered: &View,
    turn: [f64; 2],
    work: &mut WarpWork,
) -> bool {
    if turn.iter().any(|t| !t.is_finite()) || turn[0].hypot(turn[1]) < 2e-4 {
        return false;
    }
    let target = super::build_target_view(rendered, turn[0], turn[1]);
    // The target pixel's content in the rendered picture.
    let matrix = target.clip_to_clip_of(rendered);
    let m = super::to_f32_16(&matrix);
    if !valid(&m) {
        return false;
    }
    let mut pass = held(&PASS);
    if pass.is_none() {
        match Pass::new(&host.device) {
            Ok(made) => *pass = Some(made),
            Err(error) => {
                tracing::warn!(%error, "soft warp: the warp pass could not be made; the picture shows unwarped");
                return false;
            }
        }
    }
    let made = pass.as_mut().expect("just made");
    let Some(output) = made.output_for(&host.device, out_size, fmt) else {
        return false;
    };
    let Some(heap) = made.heap_for(&host.device, picture, uav_compatible_format(fmt)) else {
        return false;
    };
    let constants = Constants { rendered_from_target: m, size: out_size, padding: [0; 2] };
    // SAFETY: an open list of ours; the picture is read in its rest state and
    // left in it; the output is private to the pass; root constants are
    // copied by value.
    unsafe {
        list.ResourceBarrier(&[transition(&output, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)]);
        list.SetDescriptorHeaps(&[Some(heap.clone())]);
        list.SetComputeRootSignature(&made.root);
        list.SetComputeRoot32BitConstants(0, WORDS, (&raw const constants).cast(), 0);
        let gpu = heap.GetGPUDescriptorHandleForHeapStart();
        let stride = u64::from(host.device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV));
        list.SetComputeRootDescriptorTable(1, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: gpu.ptr });
        list.SetComputeRootDescriptorTable(2, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: gpu.ptr + stride });
        list.SetPipelineState(&made.pipeline);
        list.Dispatch(out_size[0].div_ceil(8), out_size[1].div_ceil(8), 1);
        list.ResourceBarrier(&[transition(&output, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
    }
    // The caller keeps it until the list has run.
    work.output = Some(output);
    super::WARPED_FRAMES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    true
}
