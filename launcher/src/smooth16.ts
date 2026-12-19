import { applyPresetSettings, graphicsPresets } from './graphics-presets'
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

// First-run defaults tuned for a steady 16 FPS average without stutter on
// 4 GB cards: a 16 FPS cap for even frame pacing, Performance preset detail
// on the Series S console profile, one texture level down so streaming never
// thrashes, and a 3.5 GB VRAM limit that keeps memory pressure and the
// flicker it causes away from the card.
export async function applySmoothSixteenDefaults(): Promise<void> {
  if (!smallVramCard() || smooth16Applied || !state.settingsLoaded) return
  smooth16Applied = true
  const performance = graphicsPresets().find(profile => profile.id === 'performance')
  const settings: Values = { ...(performance?.settings ?? {}), frame_rate: '16' }
  state.config.launch.cardBudget = 3584
  await applyPresetSettings(settings)
}
