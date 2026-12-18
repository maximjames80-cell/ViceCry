/* ============================================================================
 * VICECRY Launcher — Interface Sound Engine (Web Audio, zero assets)
 * ----------------------------------------------------------------------------
 * Every sound is synthesized on the fly (oscillators + noise envelopes), so
 * the launcher ships no binary audio files and stays fully offline.
 *
 * Rules:
 *  - The AudioContext is created lazily inside the first real user gesture
 *    (pointerdown/keydown), per WebView autoplay policy. Before that, and
 *    whenever sounds are disabled, every call is a cheap no-op.
 *  - Hover / click / toggle sounds attach by event delegation on `document`,
 *    so every current and future button gets them without per-page wiring.
 *  - The master switch + volume live in Settings → Game & Launcher and are
 *    persisted in localStorage ('vicecry.sounds'), independent of game config.
 *  - Nothing here may ever throw: every entry point is guarded.
 * ============================================================================ */

type SoundPrefs = { enabled: boolean; volume: number }

const STORAGE_KEY = 'vicecry.sounds'
const DEFAULT_PREFS: SoundPrefs = { enabled: true, volume: 0.6 }

let prefs: SoundPrefs = loadPrefs()
let ctx: AudioContext | null = null
let unlocked = false
let installed = false
let lastHover: Element | null = null
let lastPaneTab: string | null = null

function loadPrefs(): SoundPrefs {
  try {
    if (typeof localStorage === 'undefined') return { ...DEFAULT_PREFS }
    const raw = localStorage.getItem(STORAGE_KEY)
    if (!raw) return { ...DEFAULT_PREFS }
    const parsed: unknown = JSON.parse(raw)
    const source = parsed as Partial<SoundPrefs> | null
    return {
      enabled: typeof source?.enabled === 'boolean' ? source.enabled : DEFAULT_PREFS.enabled,
      volume: typeof source?.volume === 'number' && Number.isFinite(source.volume)
        ? Math.min(1, Math.max(0, source.volume))
        : DEFAULT_PREFS.volume,
    }
  } catch {
    return { ...DEFAULT_PREFS }
  }
}

function persistPrefs(): void {
  try {
    if (typeof localStorage !== 'undefined') localStorage.setItem(STORAGE_KEY, JSON.stringify(prefs))
  } catch {
    // Storage unavailable: the choice lasts for this session only.
  }
}

function getSoundPrefs(): SoundPrefs {
  return { ...prefs }
}

function setSoundEnabled(on: boolean): void {
  prefs.enabled = on
  persistPrefs()
  if (on) {
    unlockAudio()
    success()
  }
}

function setSoundVolume(value: number): void {
  prefs.volume = Number.isFinite(value) ? Math.min(1, Math.max(0, value)) : DEFAULT_PREFS.volume
  persistPrefs()
}

/** Create/resume the context only from inside a user gesture handler. */
function unlockAudio(): void {
  try {
    unlocked = true
    if (!prefs.enabled) return
    if (!ctx) {
      const Ctor = window.AudioContext ??
        (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext
      if (!Ctor) return
      ctx = new Ctor()
    }
    if (ctx.state === 'suspended') void ctx.resume().catch(() => undefined)
  } catch {
    ctx = null
  }
}

/** Returns the context only when playback is currently allowed. */
function playback(): AudioContext | null {
  if (!unlocked || !prefs.enabled || prefs.volume <= 0 || typeof window === 'undefined') return null
  if (!ctx) return null
  try {
    if (ctx.state === 'suspended') void ctx.resume().catch(() => undefined)
    if (ctx.state === 'running') return ctx
  } catch {
    ctx = null
  }
  return null
}

type ToneSpec = {
  type: OscillatorType
  freq: number
  endFreq?: number
  dur: number
  gain: number
  delay?: number
}

function tone(spec: ToneSpec): void {
  const ac = playback()
  if (!ac) return
  try {
    const at = ac.currentTime + (spec.delay ?? 0)
    const osc = ac.createOscillator()
    const amp = ac.createGain()
    osc.type = spec.type
    osc.frequency.setValueAtTime(Math.max(1, spec.freq), at)
    if (spec.endFreq) osc.frequency.exponentialRampToValueAtTime(Math.max(1, spec.endFreq), at + spec.dur)
    amp.gain.setValueAtTime(0.0001, at)
    amp.gain.exponentialRampToValueAtTime(Math.max(0.0002, spec.gain * prefs.volume), at + 0.01)
    amp.gain.exponentialRampToValueAtTime(0.0001, at + spec.dur)
    osc.connect(amp)
    amp.connect(ac.destination)
    osc.start(at)
    osc.stop(at + spec.dur + 0.03)
  } catch {
    // Audio is a garnish; never let it break the UI.
  }
}

type NoiseSpec = {
  dur: number
  gain: number
  from: number
  to: number
  q?: number
  delay?: number
}

/** A band-passed white-noise burst: ticks, clicks and whooshes. */
function hiss(spec: NoiseSpec): void {
  const ac = playback()
  if (!ac) return
  try {
    const frames = Math.max(1, Math.floor(ac.sampleRate * spec.dur))
    const buffer = ac.createBuffer(1, frames, ac.sampleRate)
    const data = buffer.getChannelData(0)
    for (let i = 0; i < frames; i++) data[i] = Math.random() * 2 - 1
    const source = ac.createBufferSource()
    source.buffer = buffer
    const band = ac.createBiquadFilter()
    band.type = 'bandpass'
    band.Q.value = spec.q ?? 1.2
    const at = ac.currentTime + (spec.delay ?? 0)
    band.frequency.setValueAtTime(Math.max(1, spec.from), at)
    band.frequency.exponentialRampToValueAtTime(Math.max(1, spec.to), at + spec.dur)
    const amp = ac.createGain()
    amp.gain.setValueAtTime(0.0001, at)
    amp.gain.exponentialRampToValueAtTime(Math.max(0.0002, spec.gain * prefs.volume), at + spec.dur * 0.3)
    amp.gain.exponentialRampToValueAtTime(0.0001, at + spec.dur)
    source.connect(band)
    band.connect(amp)
    amp.connect(ac.destination)
    source.start(at)
    source.stop(at + spec.dur + 0.03)
  } catch {
    // Ignore: sounds must never block or break the UI.
  }
}

function hover(): void {
  tone({ type: 'sine', freq: 1560, endFreq: 1980, dur: 0.055, gain: 0.045 })
}

function click(): void {
  tone({ type: 'square', freq: 1850, endFreq: 1180, dur: 0.04, gain: 0.045 })
  hiss({ dur: 0.045, gain: 0.03, from: 3400, to: 1600, q: 1.6 })
}

function toggleBlip(): void {
  tone({ type: 'triangle', freq: 740, endFreq: 990, dur: 0.07, gain: 0.055 })
}

function success(): void {
  tone({ type: 'sine', freq: 659, dur: 0.09, gain: 0.06 })
  tone({ type: 'sine', freq: 988, dur: 0.13, gain: 0.06, delay: 0.085 })
}

function error(): void {
  tone({ type: 'sawtooth', freq: 210, endFreq: 125, dur: 0.22, gain: 0.06 })
  hiss({ dur: 0.18, gain: 0.022, from: 860, to: 260, q: 0.9 })
}

function whoosh(): void {
  hiss({ dur: 0.34, gain: 0.075, from: 380, to: 2500, q: 0.8 })
}

/* ---------------------------------------------------------------------------
 * Delegated interaction hooks: one set of listeners covers the whole app,
 * including pages not mounted yet, without touching any page module.
 * ------------------------------------------------------------------------ */

const INTERACTIVE = 'button, a[href], summary, [role="tab"], [role="radio"], [role="switch"], .clickable'

function interactiveTarget(event: Event): HTMLElement | null {
  const node = event.target
  if (!(node instanceof Element)) return null
  const hit = node.closest(INTERACTIVE)
  return hit instanceof HTMLElement && document.contains(hit) ? hit : null
}

function onPointerOver(event: Event): void {
  const hit = interactiveTarget(event)
  if (!hit || hit === lastHover) return
  lastHover = hit
  if ((hit as HTMLButtonElement).disabled) return
  hover()
}

function onPointerOut(event: Event): void {
  const node = event.target
  if (node instanceof Element && lastHover && (node === lastHover || node.contains(lastHover))) lastHover = null
}

function onClick(event: Event): void {
  const hit = interactiveTarget(event)
  if (!hit || (hit as HTMLButtonElement).disabled) return
  // Switches answer with their own blip when the change event lands.
  if (hit.closest('.switch')) return
  click()
}

function syncVolumeReadout(input: HTMLInputElement): void {
  const pct = Number(input.value)
  setSoundVolume(Number.isFinite(pct) ? pct / 100 : DEFAULT_PREFS.volume)
  const readout = document.getElementById('launcher-soundVolume-readout')
  if (readout) readout.textContent = `${Math.round(pct)}%`
}

function onChange(event: Event): void {
  const target = event.target
  if (!(target instanceof HTMLInputElement)) return
  if (target.dataset.launcher === 'soundEnabled') {
    setSoundEnabled(target.checked)
    return
  }
  if (target.dataset.launcher === 'soundVolume') {
    syncVolumeReadout(target)
    toggleBlip()
    return
  }
  if (target.type === 'checkbox' || target.getAttribute('role') === 'switch') toggleBlip()
}

function onInput(event: Event): void {
  const target = event.target
  if (target instanceof HTMLInputElement && target.dataset.launcher === 'soundVolume') syncVolumeReadout(target)
}

/** Saved/error feedback chimes, read straight off the status pill + notice. */
function watchStatusSounds(): void {
  if (typeof MutationObserver === 'undefined') return
  try {
    const observer = new MutationObserver(mutations => {
      for (const mutation of mutations) {
        const node = mutation.target
        if (!(node instanceof HTMLElement)) continue
        if (node.id === 'settings-sync-pill') {
          if (mutation.attributeName !== 'class') continue
          if (node.classList.contains('is-flash')) success()
          else if (node.classList.contains('is-error')) error()
        } else if (node.id === 'notice' && !node.hasAttribute('hidden') && node.classList.contains('error')) {
          error()
        }
      }
    })
    observer.observe(document.body, { subtree: true, attributes: true, attributeFilter: ['class', 'hidden'] })
    // Whoosh only when the visible page actually changed, not on data refreshes.
    lastPaneTab = stateTab()
    const pane = new MutationObserver(() => {
      const tab = stateTab()
      if (tab !== lastPaneTab) {
        const previous = lastPaneTab
        lastPaneTab = tab
        if (previous !== null) whoosh()
      }
    })
    pane.observe(document.body, { subtree: true, childList: true })
  } catch {
    // Observers are optional polish.
  }
}

function stateTab(): string | null {
  try {
    // Imported late to keep this module dependency-light for the test fixtures.
    return tabReader ? tabReader().tab ?? null : null
  } catch {
    return null
  }
}

let tabReader: (() => { tab?: string }) | null = null

/** main.ts injects the state reader so sound.ts itself imports no modules. */
function provideStateReader(reader: () => { tab?: string }): void {
  tabReader = reader
}

function install(): void {
  if (installed || typeof document === 'undefined') return
  installed = true
  document.addEventListener('pointerdown', unlockAudio, true)
  document.addEventListener('keydown', unlockAudio, true)
  document.addEventListener('pointerover', onPointerOver, true)
  document.addEventListener('pointerout', onPointerOut, true)
  document.addEventListener('click', onClick, true)
  document.addEventListener('change', onChange, true)
  document.addEventListener('input', onInput, true)
  watchStatusSounds()
}

install()

const sfx = { hover, click, toggle: toggleBlip, success, error, whoosh }

export { getSoundPrefs, provideStateReader, setSoundEnabled, setSoundVolume, sfx }
