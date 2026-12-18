/* ============================================================================
 * VICECRY Launcher — Title Bar Brand & Status Strip
 * ----------------------------------------------------------------------------
 * The frameless window titlebar carries the brand block (emblem, VICECRY
 * wordmark, launcher version), a live session status pill and the GPU chip.
 * Markup is rendered by mountShell; the status is refreshed by the one-second
 * wireEvents heartbeat in main.ts (never from sandbox-extracted functions).
 * ============================================================================ */

import { t } from './i18n'
import { compactGpuName, el } from './render'
import { state } from './state'

const EMBLEM = `<svg viewBox="0 0 96 96" aria-hidden="true" focusable="false">
  <defs>
    <linearGradient id="vc-brand-gradient" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0" stop-color="#d8b4fe"/>
      <stop offset="0.5" stop-color="#a855f7"/>
      <stop offset="1" stop-color="#6d28d9"/>
    </linearGradient>
  </defs>
  <rect x="6" y="6" width="84" height="84" rx="22" fill="url(#vc-brand-gradient)"/>
  <path d="M28 30h11.5L48 55l8.5-25H68L52.6 68h-9.2L28 30Z" fill="#120826"/>
</svg>`

function titlebarBrandHtml(): string {
  const version = state.boot?.appVersion
  return `
    <div class="titlebar-left">
      <div class="titlebar-brand" data-tauri-drag-region>
        <span class="brand-emblem" aria-hidden="true">${EMBLEM}</span>
        <span class="brand-name" data-tauri-drag-region>VICECRY</span>
        ${version ? `<span class="brand-version" dir="ltr">v${version}</span>` : ''}
      </div>
      <span class="titlebar-status" id="titlebar-status" role="status">
        <span class="dot ok" id="titlebar-status-dot"></span>
        <span class="titlebar-status-text" id="titlebar-status-text"></span>
      </span>
      <span class="titlebar-gpu" id="titlebar-gpu" hidden></span>
    </div>`
}

function updateTitlebarStatus(): void {
  const text = el('titlebar-status-text')
  const dot = el('titlebar-status-dot')
  if (!text || !dot) return
  const busy = !!state.process?.active || state.starting || state.stopping
  const live = document.getElementById('rail-status-text')?.textContent ?? ''
  if (busy && live) {
    text.textContent = live
    dot.className = state.stopping ? 'dot warn' : 'dot live'
  } else {
    text.textContent = t('Ready')
    dot.className = state.firstRunPending || !state.ready ? 'dot warn' : 'dot ok'
  }
  const gpu = el('titlebar-gpu')
  if (gpu) {
    gpu.textContent = compactGpuName(state.hardware?.gpu)
    gpu.hidden = !state.hardware?.gpu && !state.hardwarePending
  }
}

export { titlebarBrandHtml, updateTitlebarStatus }
