/* ============================================================================
 * VICECRY Launcher — Intro Splash
 * ----------------------------------------------------------------------------
 * A fullscreen branded intro shown while the shell boots behind it:
 *   - the ViceCry emblem and wordmark animate in, a shimmer bar loads,
 *   - a click or any keypress skips straight into the launcher,
 *   - once the app signals readiness the splash dissolves into the UI.
 * When the user's animation preference is off (html[data-animations='off'])
 * the CSS kill-switch in style.css freezes every splash animation, and the
 * module dismisses it statically after a short beat instead of animating.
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
let appReady = false
let entranceDone = false
let dismissed = false
let skipKey: ((event: KeyboardEvent) => void) | null = null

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

function tryDismiss(): void {
  if (!appReady || !entranceDone || dismissed) return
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

function mountSplash(): void {
  if (splash || typeof document === 'undefined' || document.getElementById('splash')) return
  const node = document.createElement('div')
  node.id = 'splash'
  node.className = 'splash'
  node.setAttribute('role', 'button')
  node.setAttribute('aria-label', 'ViceCry')
  node.innerHTML = splashHtml()
  node.addEventListener('pointerdown', () => {
    // The pointerdown also unlocks the audio context (capture listener in sound.ts).
    entranceDone = true
    appReady = true
    dismiss()
  })
  skipKey = () => {
    entranceDone = true
    appReady = true
    dismiss()
  }
  window.addEventListener('keydown', skipKey, true)
  document.body.appendChild(node)
  document.documentElement.setAttribute('data-splash', 'active')
  splash = node
  pollVersion()
  window.setTimeout(() => {
    entranceDone = true
    tryDismiss()
  }, ENTRANCE_MS)
}

/** Called by main.ts once the shell has mounted (or failed visibly). */
function notifySplashReady(): void {
  appReady = true
  tryDismiss()
}

export { mountSplash, notifySplashReady }
