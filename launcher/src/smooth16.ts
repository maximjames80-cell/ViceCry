import { applyPresetSettings } from './graphics-presets'
import { state } from './state'
import type { Values } from './types'

let smooth16Applied = false

// 4.5 GiB covers 4 GB cards (4294 MiB) with driver rounding margin.
export function smallVramCard(): boolean {
  const bytes = state.hardware?.vramBytes
  return bytes != null && bytes > 0 && bytes <= 4.5 * 2 ** 30
}

export function smooth16Active(): boolean {
  return smooth16Applied
}

// First-run defaults tuned for smooth native 1280x800 (NO DLSS/FSR/XeSS/FG)
// on 4 GB cards such as the RTX 3050 Ti Laptop (Build 6):
// - Keep native resolution (upscaler off / native, no frame generation)
// - Keep hardware RT active (capped at 128 MiB sparse pool) so interior
//   screen-probe GI hits walls instead of sky radiance
// - Medium GI/lighting/timecycle + 1 level down streamed textures + capped
//   upgrades per frame + aggressive shadow/volumetric/post-FX relief
export const NATIVE_4GB_SETTINGS: Values = {
  upscaler: 'dlss',
  upscaler_mode: 'native',
  upscaler_sharpening: 'off',
  upscaler_sharpener: 'rcas',
  scaling_mode: '1/1',
  frame_generation: 'off',
  frame_rate: '30',
  desired_fps: '30',
  taa: '2',
  manual_mip_bias: '0',
  texture_detail: '1 level down',
  draw_scale: '40%',
  vehicle_lod_bias: '-0.5',
  small_cull_threshold: '4',
  max_tex_upgrades_per_frame: '2',
  lod_scale: '0.5',
  grass_lod: '0.25',
  crowd_density: '40%',
  traffic_density: '40%',
  neural_rendering_scale: '50%',
  bvh_quality: 'low',
  rt_directional_shadows: 'low',
  rt_local_shadows: 'low',
  rt_lod_light_shadows: 'off',
  rt_dynamic_shadows: 'off',
  global_illumination_quality: 'medium',
  lighting_quality: 'medium',
  alpha_transmission: 'low',
  timecycle_quality: 'medium',
  reflection_quality: 'low',
  mirror_quality: 'low',
  water_reflection_ssr: 'off',
  water_reflection_res_x: '256',
  water_reflection_res_y: '128',
  ssro_sample_count: '1',
  lens_flares_screen_res_div_exponent: '4',
  directional_shadow_quality: 'low',
  local_shadow_quality: 'low',
  shadow_soft_shadows: 'low',
  shadow_alpha_shadow_quality: 'low',
  shadow_grass_shadows: 'low',
  shadow_long_shadows: 'off',
  shadow_particle_shadows: 'off',
  shadow_alpha_tinted_shadows: 'off',
  world_height_shadow_quality: '0',
  directional_screen_space_shadow_quality: '0',
  volumetrics_quality: 'low',
  volumetrics_lighting_quality: 'low',
  volumetrics_raymarch_resolution_unclamped: 'off',
  ped_max_texture_quality: 'medium',
  ped_prop_max_texture_quality: 'low',
  vehicle_max_texture_quality: 'medium',
  weapon_max_texture_quality: 'medium',
  texture_streaming_quality: 'low',
  decoration_resolution_shift: '1',
  decal_quality: 'low',
  hair_gpu_memory_budget: 'low',
  vehicle_hd_count: '0',
  tessellation: 'low',
  tree_tessellation_enabled: 'off',
  tree_quality: 'low',
  imposter_quality: 'low',
  pom_quality: 'low',
  fur_display_quality: 'low',
  hair_simulation_quality: 'low',
  deepsurface_quality: 'low',
  particle_quality: 'low',
  subsurface_scatter_quality: 'low',
  water_quality: 'low',
  water_lighting_quality: 'low',
  water_simulation_quality: 'low',
  water_surface_wave_sim_quality: 'low',
  water_tessellation_quality: 'low',
  map_msaa: 'off',
  vrs_enabled: 'off',
  depth_of_field: 'off',
  motion_blur: 'off',
  heat_haze: 'off',
  vignette: 'off',
}

export async function applySmoothSixteenDefaults(): Promise<void> {
  if (!smallVramCard() || smooth16Applied || !state.settingsLoaded) return
  smooth16Applied = true
  state.config.launch.cardBudget = 3328
  state.config.launch.streamBudget = 1536
  state.config.launch.keptMipsMb = 16
  state.config.launch.rt = 'hardware'
  await applyPresetSettings(NATIVE_4GB_SETTINGS)
}
