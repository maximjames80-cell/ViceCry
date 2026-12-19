import { invoke } from '@tauri-apps/api/core'
import { icons } from '../controls'
import { setNotice } from '../feedback'
import { t } from '../i18n'
import { flushSettingWrites, saveConfig, saveTitleSetting } from '../persistence'
import { isNvidiaGpu, tx } from '../render'
import { state } from '../state'
import type { TuneProcess, TuningState } from '../types'
import { esc } from '../ui'
import { views } from '../views'

// ViceCry Boost + PC Tuning, ported from the 1.0.3 launcher onto the 0.7.2
// modular UI. The Boost preset targets a 4 GB card (RTX 3050 Ti) WITHOUT
// touching in-game quality: full textures, full lighting/shadow/reflection
// quality, full crowd and traffic density. Every lever it pulls is
// presentation- or memory-side only: DLSS + Frame Generation, the 3 GB
// residency budget (the VRAM Budget's own floor) that leaves the Windows
// desktop and the launcher's own webview ~512 MB of video memory (a starved
// desktop compositor is what ghosts the launcher window while the game runs),
// plus the quality-neutral streaming/pacing flags the launcher injects for
// ≤4 GB cards. Frame rate is capped at 40 with 2x generation so a busy scene
// holds the presented 30–40 FPS while the internal render stays at 15–20 or
// better.

async function applyBoost(): Promise<void> {
  state.setupBusy = 'boost'
  views.renderPane()
  try {
    const nvidia = isNvidiaGpu()
    state.config.launch.console = 'series-s'
    // The VRAM Budget's own floor: 3 GB. On a 4 GB card (~3.3 GB usable) this
    // keeps ~512 MB for the desktop compositor and the launcher webview. A
    // starved compositor is what made the launcher window freeze while the
    // game ran, and spilled video memory is what tanked frame pacing in
    // crowded areas. (It was 2.75 GB once; 3 GB is the lowest the slider
    // offers, and the engine's texture line is sized for it.)
    state.config.launch.cardBudget = 3072
    if (nvidia) {
      // The 3050 Ti needs the unlocker for DLSS Frame Generation.
      state.config.launch.useMfgUnlocker = true
    }
    const put = (key: string, value: string): void => {
      saveTitleSetting(key, value, undefined, 0)
    }
    put('upscaler', nvidia ? 'dlss' : 'fsr')
    put('frame_generator', nvidia ? 'dlss' : 'fsr')
    put('frame_generation', '2x')
    put('upscaler_mode', 'performance')
    put('frame_rate', '40')
    if (nvidia) put('reflex', 'boost')
    // Nothing else is written on purpose: texture detail, lighting, shadows,
    // reflections, GI, crowd and traffic density all stay at the game's own
    // full-quality defaults. Restoring a previously lowered value matters as
    // much as not lowering a new one, so explicit defaults are written back.
    for (const [key, value] of [
      ['texture_detail', 'default'],
      ['crowd_density', '100%'],
      ['traffic_density', '100%'],
      ['draw_scale', '100%'],
      ['lod_scale', '1.0'],
      ['grass_lod', '1.0'],
      ['vehicle_hd_count', '8'],
    ] as [string, string][]) {
      put(key, value)
    }
    await flushSettingWrites(tx('ViceCry Boost'))
    await saveConfig(t('ViceCry Boost applied'))
    setNotice(tx('Boost applied: Series S, full in-game quality (no texture, lighting, shadow or crowd reductions), 3 GB video memory budget with desktop headroom, 40 FPS cap, DLSS Performance + Frame Generation 2x + Reflex Boost on NVIDIA (FSR elsewhere). Targets a stable 15–20 FPS internal render and 30–40 FPS presented in busy areas.'))
  } catch (error) {
    setNotice(error, true)
  } finally {
    state.setupBusy = null
    views.renderPane()
  }
}

export function renderBoostCard(): string {
  const boostActive = state.config.launch.console === 'series-s' && state.config.launch.cardBudget === 3072
  return `
    <section class="runtimes-header-bar" aria-label="${tx('ViceCry Boost')}">
      <div class="runtimes-summary">
        <div class="runtimes-summary-top">
          <span class="card-title">${tx('ViceCry Boost')}</span>
          <span class="readiness-pill">
            <span class="dot ${boostActive ? 'ok' : 'hollow'}"></span>
            <span>${boostActive ? t('Preset set') : t('Not applied')}</span>
          </span>
        </div>
        <p class="runtime-detail">${tx('One click for a 4 GB card: Series S profile, full in-game quality — no texture, lighting, shadow, crowd or traffic reductions — 3 GB video memory budget with desktop headroom, 40 FPS cap, DLSS Performance + Frame Generation 2x + Reflex Boost on NVIDIA (FSR elsewhere). Targets a stable 15–20 FPS internal render and 30–40 FPS presented, also in busy areas.')}</p>
      </div>
      <div class="runtimes-top-actions">
        <button type="button" class="btn primary" data-action="boost-apply"${state.setupBusy ? ' disabled' : ''}>
          ${icons.check}<span>${boostActive ? t('Reapply Boost') : t('Apply ViceCry Boost')}</span>
        </button>
      </div>
    </section>`
}

export function renderPcTuning(): string {
  const tuning = state.config.pcTuning
  if (!tuning) return ''
  const active = state.tuningState?.applied ?? false
  const parts: [keyof typeof tuning, string, string][] = [
    ['powerScheme', t('High performance power scheme'), t('Switches to High performance during play and back afterwards.')],
    ['gameMode', t('Game Mode on, Game DVR off'), t('No background recording, no Game Bar overlay.')],
    ['gpuPreference', t('High-performance GPU for vicecry.exe'), t('Matters on laptops with two GPUs.')],
  ]
  const rows = parts
    .map(
      ([key, label, detail]) => `
      <div class="setting-row">
        <div class="setting-info">
          <span class="setting-label">${esc(label)}</span>
          <span class="setting-detail">${esc(detail)}</span>
        </div>
        <button type="button" class="btn sm ${tuning[key] ? 'primary' : ''}" data-action="pc-tuning-part" data-part="${key}"${!tuning.enabled || state.tuningBusy ? ' disabled' : ''}>${icons.check}<span>${tuning[key] ? t('On') : t('Off')}</span></button>
      </div>`,
    )
    .join('')
  const processes = state.tuningProcesses ?? []
  const chips = processes
    .map(p => {
      const on = tuning.suspendProcesses.includes(p.name)
      return `
        <button type="button" class="btn sm ${on ? 'primary' : ''}" data-action="pc-tuning-proc" data-name="${esc(p.name)}" title="${esc(p.name)} · ${p.memoryMb} MB"${!tuning.enabled || state.tuningBusy ? ' disabled' : ''}>
          ${on ? icons.check : ''}<span>${esc(p.name)} · ${p.memoryMb} MB</span>
        </button>`
    })
    .join('')
  return `
    <section class="runtimes-header-bar" aria-label="${tx('PC Tuning')}">
      <div class="runtimes-summary">
        <div class="runtimes-summary-top">
          <span class="card-title">${tx('PC Tuning')}</span>
          <span class="readiness-pill">
            <span class="dot ${active ? 'ok' : 'hollow'}"></span>
            <span>${active ? t('Applied while playing') : tuning.enabled ? t('On — applies at game start') : t('Off')}</span>
          </span>
        </div>
        <p class="runtime-detail">${tx('Puts the PC into a performance mode while the game runs and restores everything afterwards. Windows services and security software can never be paused. Current power scheme: {0}.', state.tuningState?.scheme ?? t('unknown'))}</p>
      </div>
      <div class="runtimes-top-actions">
        <button type="button" class="btn sm" data-action="pc-tuning-restore"${state.tuningBusy ? ' disabled' : ''}>${icons.refresh}<span>${tx('Restore')}</span></button>
        <button type="button" class="btn ${tuning.enabled ? '' : 'primary'}" data-action="pc-tuning-toggle"${state.tuningBusy ? ' disabled' : ''}>
          ${icons.check}<span>${tuning.enabled ? t('Turn off') : t('Turn on')}</span>
        </button>
      </div>
    </section>
    <section class="card" aria-label="${tx('PC Tuning')}">
      ${rows}
      <div class="setting-row">
        <div class="setting-info">
          <span class="setting-label">${tx('Pause background programs during play')}</span>
          <span class="setting-detail">${tx('Pick programs below; they are paused while the game runs and resumed afterwards. The list ships empty.')}</span>
        </div>
      </div>
      <div class="runtime-actions">${chips || `<div class="empty-state">${tuning.enabled ? t('Loading running programs…') : t('Turn PC Tuning on to pick programs.')}</div>`}</div>
    </section>`
}

// The System page mounts the tuning card on every renderPane. Re-rendering
// from here unconditionally made mounted() call refreshTuning again and spun
// the webview's event loop until nothing on the page answered clicks (the
// "one click and the launcher is dead" freeze). mounted() must fetch once per
// entry into the tab, never per re-render; refreshTuning itself only redraws
// when the fetched state actually differs from what the page was drawn with
// and drops stale responses from superseded requests.
let tuningRequest = 0
let renderedTuning: string | null = null
let tuningFetched = false

// The shell calls this when the System tab is entered so the next mount
// fetches fresh tuning state instead of reusing the previous visit's.
export function resetTuningFetch(): void {
  tuningFetched = false
}

export function mountTuningCard(): void {
  if (tuningFetched) return
  tuningFetched = true
  void refreshTuning()
}

export async function refreshTuning(): Promise<void> {
  const request = ++tuningRequest
  let next: TuningState | null = null
  try {
    next = await invoke<TuningState | null>('pc_tuning_state', { config: state.config })
  } catch {
    next = null
  }
  if (request !== tuningRequest) return
  state.tuningState = next
  tuningFetched = true
  if (state.tab !== 'System') return
  const snapshot = JSON.stringify(next)
  if (snapshot === renderedTuning) return
  renderedTuning = snapshot
  views.renderPane()
}

async function loadTuningProcesses(): Promise<void> {
  if (state.tuningProcesses) return
  try {
    state.tuningProcesses = await invoke<TuneProcess[]>('pc_tuning_processes')
  } catch (error) {
    setNotice(error, true)
  }
}

async function toggleTuning(): Promise<void> {
  state.tuningBusy = true
  views.renderPane()
  try {
    state.config.pcTuning.enabled = !state.config.pcTuning.enabled
    if (state.config.pcTuning.enabled) await loadTuningProcesses()
    await saveConfig(state.config.pcTuning.enabled ? t('PC Tuning on') : t('PC Tuning off'))
  } catch (error) {
    setNotice(error, true)
  } finally {
    state.tuningBusy = false
    views.renderPane()
  }
}

async function toggleTuningPart(part: 'powerScheme' | 'gameMode' | 'gpuPreference'): Promise<void> {
  state.config.pcTuning[part] = !state.config.pcTuning[part]
  await saveConfig(t('PC Tuning'))
  views.renderPane()
}

async function toggleTuningProcess(name: string): Promise<void> {
  const list = state.config.pcTuning.suspendProcesses
  const index = list.indexOf(name)
  if (index >= 0) list.splice(index, 1)
  else list.push(name)
  await saveConfig(t('PC Tuning'))
  views.renderPane()
}

async function restoreTuning(): Promise<void> {
  state.tuningBusy = true
  views.renderPane()
  try {
    const notes = await invoke<string[]>('pc_tuning_restore', { config: state.config })
    setNotice(notes.length ? notes.join('\n') : t('Nothing to restore.'))
  } catch (error) {
    setNotice(error, true)
  } finally {
    state.tuningBusy = false
    await refreshTuning()
    views.renderPane()
  }
}

export async function runTuningAction(name: string, triggerBtn?: HTMLButtonElement): Promise<void> {
  switch (name) {
    case 'boost-apply':
      await applyBoost()
      break
    case 'pc-tuning-toggle':
      await toggleTuning()
      break
    case 'pc-tuning-restore':
      await restoreTuning()
      break
    case 'pc-tuning-part': {
      const part = triggerBtn?.dataset.part as 'powerScheme' | 'gameMode' | 'gpuPreference' | undefined
      if (part) await toggleTuningPart(part)
      break
    }
    case 'pc-tuning-proc': {
      const name = triggerBtn?.dataset.name
      if (name) await toggleTuningProcess(name)
      break
    }
  }
}
