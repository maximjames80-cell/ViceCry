/* ============================================================================
 * VICECRY Launcher — Intro Splash
 * ----------------------------------------------------------------------------
 * The splash exists twice by design:
 *   - index.html ships a static copy (styled by /splash.css) so the intro
 *     paints the instant the webview shows, before any JavaScript runs,
 *   - this module adopts that node, wires skip handling and version polling,
 *     and removes it only when something real is behind it.
 *
 * Dismissal is readiness-gated: a click or any keypress skips the rest of the
 * entrance animation, but never dismisses into an empty window. When the
 * shell is not on screen yet the splash holds a "preparing" state and
 * dissolves the moment the shell — or the failsafe error card — is mounted.
 *
 * When the user's animation preference is off (html[data-animations='off'])
 * the CSS kill-switch freezes every splash animation, and the module
 * dismisses it statically after a short beat instead of animating.
 * ============================================================================ */

import { t } from './i18n'
import { sfx } from './sound'
import { state } from './state'

const ENTRANCE_MS = 2100
const EXIT_MS = 520
const OFF_DELAY_MS = 700
const VERSION_POLL_MS = 200
const VERSION_POLLS = 20

const WORDMARK = 'VICECRY'

let splash: HTMLElement | null = null
let shellMounted = false
let entranceDone = false
let skipRequested = false
let dismissed = false
let skipKey: ((event: KeyboardEvent) => void) | null = null

/** Pure gate: the splash may only leave when something real is behind it. */
function splashDismissAllowed(shellReady: boolean, userDone: boolean, gone: boolean): boolean {
  return shellReady && userDone && !gone
}

function emblemSvg(): string {
  return `<svg viewBox="0 0 96 96" aria-hidden="true" focusable="false">
    <defs>
      <linearGradient id="vc-splash-gradient" x1="0" y1="0" x2="1" y2="1">
        <stop offset="0" stop-color="#d8b4fe"/>
        <stop offset="0.5" stop-color="#a855f7"/>
        <stop offset="1" stop-color="#6d28d9"/>
      </linearGradient>
    </defs>
    <rect x="6" y="6" width="84" height="84" rx="22" fill="url(#vc-splash-gradient)"/>
    <path d="M28 30h11.5L48 55l8.5-25H68L52.6 68h-9.2L28 30Z" fill="#120826"/>
    <path d="M28 30h11.5L48 55l8.5-25H68" fill="none" stroke="#f3e8ff" stroke-opacity="0.5" stroke-width="2" stroke-linecap="round"/>
  </svg>`
}

function splashHtml(): string {
  return `
    <div class="splash-glow" aria-hidden="true"><i></i><i></i><i></i></div>
    <div class="splash-core">
      <div class="splash-emblem" aria-hidden="true">${emblemSvg()}</div>
      <h1 class="splash-wordmark" aria-label="${WORDMARK}">
        ${WORDMARK.split('').map((letter, index) => `<span style="--vc-letter: ${index}">${letter}</span>`).join('')}
      </h1>
      <p class="splash-by">${t('by VortexAI')}</p>
      <div class="splash-bar" role="progressbar" aria-label="ViceCry"><i></i></div>
      <p class="splash-hint">${t('Click to start')}</p>
      <p class="splash-ver" id="splash-version"></p>
    </div>`
}

function syncVersion(): void {
  const ver = document.getElementById('splash-version')
  if (!ver) return
  const version = state.boot?.appVersion
  if (version) ver.textContent = `v${version}`
}

function pollVersion(): void {
  let polls = 0
  const timer = window.setInterval(() => {
    polls += 1
    syncVersion()
    if (versionKnown() || polls >= VERSION_POLLS || dismissed) window.clearInterval(timer)
  }, VERSION_POLL_MS)
}

function versionKnown(): boolean {
  return !!state.boot?.appVersion
}

function skipListener(): void {
  if (!skipKey) return
  window.removeEventListener('keydown', skipKey, true)
  skipKey = null
}

function hint(text: string): void {
  const node = splash?.querySelector<HTMLElement>('.splash-hint')
  if (node) node.textContent = text
}

function tryDismiss(): void {
  if (!splashDismissAllowed(shellMounted, entranceDone, dismissed)) return
  dismiss()
}

function dismiss(): void {
  if (dismissed) return
  dismissed = true
  skipListener()
  const node = splash
  splash = null
  document.documentElement.removeAttribute('data-splash')
  if (!node) return
  const animated = document.documentElement.dataset.animations !== 'off'
  if (animated) {
    sfx.whoosh()
    node.classList.add('is-leaving')
    window.setTimeout(() => node.remove(), EXIT_MS)
  } else {
    // Animations off: leave statically after one quiet beat.
    window.setTimeout(() => node.remove(), OFF_DELAY_MS)
  }
}

function requestSkip(): void {
  if (dismissed) return
  skipRequested = true
  entranceDone = true
  if (shellMounted) {
    tryDismiss()
    return
  }
  // Nothing to dissolve into yet. Hold the splash in its preparing state
  // instead of revealing an empty window, and dismiss as soon as the shell
  // (or the failsafe card) reports itself mounted.
  splash?.classList.add('is-waiting')
  hint(t('Preparing…'))
}

function mountSplash(): void {
  if (splash || typeof document === 'undefined') return
  // Adopt the static splash shipped in index.html when it is there; only
  // build one from scratch when it is missing (raw dev page, tests).
  let node = document.getElementById('splash')
  if (node && !node.classList.contains('splash')) node = null
  if (!node) {
    node = document.createElement('div')
    node.id = 'splash'
    node.className = 'splash'
    node.setAttribute('role', 'button')
    node.setAttribute('aria-label', 'ViceCry')
    node.innerHTML = splashHtml()
    document.body.appendChild(node)
  }
  node.addEventListener('pointerdown', () => {
    // The pointerdown also unlocks the audio context (capture listener in sound.ts).
    requestSkip()
  })
  skipKey = () => requestSkip()
  window.addEventListener('keydown', skipKey, true)
  document.documentElement.setAttribute('data-splash', 'active')
  splash = node
  pollVersion()
  window.setTimeout(() => {
    entranceDone = true
    tryDismiss()
  }, ENTRANCE_MS)
}

/** Marks the shell (or failsafe card) as on screen and dismisses if due. */
function notifyShellMounted(): void {
  shellMounted = true
  tryDismiss()
}

function isShellMounted(): boolean {
  return shellMounted
}

/** Re-render the localized texts once the language is known. */
function localizeSplash(): void {
  if (!splash || dismissed) return
  hint(t(skipRequested ? 'Preparing…' : 'Click to start'))
  const by = splash.querySelector<HTMLElement>('.splash-by')
  if (by) by.textContent = t('by VortexAI')
}

export { isShellMounted, localizeSplash, mountSplash, notifyShellMounted, splashDismissAllowed }
