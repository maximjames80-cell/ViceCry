/* ============================================================================
 * VICECRY Launcher — Failsafe
 * ----------------------------------------------------------------------------
 * The launcher must never show an empty window. If the shell cannot mount —
 * bootstrap failed, a module threw, or startup hangs — this module paints a
 * self-contained branded error card into #app. It rides on inline styles and
 * its own markup only, so it cannot depend on (or be broken by) the very
 * code that just failed. The splash reads the same mounted flag, so it
 * dissolves straight onto this card instead of onto darkness.
 * ============================================================================ */

import { isShellMounted, notifyShellMounted } from './splash'

const WATCHDOG_MS = 15_000
const RETRY_ATTR = 'data-failsafe-retry'

let shown = false
let watchdog: number | null = null

function detailText(detail: unknown): string {
  if (typeof detail === 'string') return detail
  if (detail instanceof Error) return detail.message || String(detail)
  if (detail && typeof detail === 'object') {
    try {
      return JSON.stringify(detail, null, 2)
    } catch {
      return String(detail)
    }
  }
  return String(detail ?? 'Unknown error')
}

function escapeText(value: string): string {
  return value.replace(/[&<>"']/g, ch => ({
    '&': '&amp;',
    '<': '&lt;',
    '>': '&gt;',
    '"': '&quot;',
    "'": '&#39;',
  })[ch]!)
}

function emblemCard(): string {
  return `<svg viewBox="0 0 96 96" aria-hidden="true" focusable="false">
    <defs>
      <linearGradient id="vc-failsafe-gradient" x1="0" y1="0" x2="1" y2="1">
        <stop offset="0" stop-color="#d8b4fe"/>
        <stop offset="0.5" stop-color="#a855f7"/>
        <stop offset="1" stop-color="#6d28d9"/>
      </linearGradient>
    </defs>
    <rect x="6" y="6" width="84" height="84" rx="22" fill="url(#vc-failsafe-gradient)"/>
    <path d="M28 30h11.5L48 55l8.5-25H68L52.6 68h-9.2L28 30Z" fill="#120826"/>
    <path d="M28 30h11.5L48 55l8.5-25H68" fill="none" stroke="#f3e8ff" stroke-opacity="0.5" stroke-width="2" stroke-linecap="round"/>
  </svg>`
}

function card(detail: unknown, stillStarting: boolean): string {
  const head = stillStarting ? 'VICECRY is still starting' : 'VICECRY could not load'
  const body = stillStarting
    ? 'The interface is taking unusually long to start. This can happen when antivirus software scans the launcher. You can retry below.'
    : 'The launcher interface failed to start. You can retry below; if the problem stays, check the logs folder beside your ViceCry data.'
  return `
    <style>
      .failsafe {
        position: fixed;
        inset: 0;
        z-index: 900;
        display: grid;
        place-items: center;
        background: #0a0614;
        color: #e9e2f7;
        font-family: system-ui, sans-serif;
      }
      .failsafe-card {
        max-width: 560px;
        margin: 24px;
        padding: 28px 32px;
        border: 1px solid rgba(168, 85, 247, 0.35);
        border-radius: 18px;
        background: rgba(18, 8, 38, 0.92);
        box-shadow: 0 18px 60px rgba(109, 40, 217, 0.35);
        text-align: center;
      }
      .failsafe-emblem { width: 72px; height: 72px; margin: 0 auto 14px; }
      .failsafe-emblem svg { width: 100%; height: 100%; }
      .failsafe h1 { margin: 0 0 10px; font-size: 20px; letter-spacing: 0.02em; }
      .failsafe p { margin: 0 0 10px; font-size: 13px; line-height: 1.5; color: #b9a8dd; }
      .failsafe-detail {
        margin: 14px 0 18px;
        padding: 10px 12px;
        border-radius: 10px;
        background: rgba(10, 6, 20, 0.85);
        border: 1px solid rgba(168, 85, 247, 0.22);
        font-family: ui-monospace, monospace;
        font-size: 11px;
        line-height: 1.45;
        color: #d8b4fe;
        text-align: start;
        max-height: 120px;
        overflow: auto;
        overflow-wrap: anywhere;
        white-space: pre-wrap;
      }
      .failsafe button {
        appearance: none;
        border: 0;
        cursor: pointer;
        padding: 9px 22px;
        border-radius: 999px;
        font-size: 13px;
        font-weight: 700;
        color: #120826;
        background: linear-gradient(135deg, #d8b4fe, #a855f7);
      }
      .failsafe button:hover { filter: brightness(1.1); }
    </style>
    <div class="failsafe" role="alert">
      <div class="failsafe-card">
        <div class="failsafe-emblem" aria-hidden="true">${emblemCard()}</div>
        <h1>${escapeText(head)}</h1>
        <p>${escapeText(body)}</p>
        <div class="failsafe-detail">${escapeText(detailText(detail))}</div>
        <button type="button" ${RETRY_ATTR}>Retry</button>
      </div>
    </div>`
}

/**
 * Paint the error card. Safe to call from any failure path — including the
 * window error handlers — because it only touches #app with static markup.
 */
export function showFailsafe(detail: unknown, stillStarting = false): void {
  if (shown) return
  const app = document.getElementById('app')
  if (!app) return
  shown = true
  if (watchdog !== null) {
    window.clearTimeout(watchdog)
    watchdog = null
  }
  app.innerHTML = card(detail, stillStarting)
  app.querySelector<HTMLButtonElement>(`[${RETRY_ATTR}]`)?.addEventListener('click', () => {
    window.location.reload()
  })
  // The splash must dissolve onto the card, never stay on top of it.
  notifyShellMounted()
}

/**
 * Shows the card when the shell has not mounted within the watchdog budget.
 * Covers a hung bootstrap or any startup path that silently stalls.
 */
export function armBootWatchdog(): void {
  if (watchdog !== null) return
  watchdog = window.setTimeout(() => {
    watchdog = null
    if (!isShellMounted()) {
      showFailsafe('The launcher interface did not finish starting in time.', true)
    }
  }, WATCHDOG_MS)
}

/**
 * Last-resort safety net: any uncaught error before the shell exists paints
 * the card instead of leaving a silent empty window behind the splash.
 */
export function installGlobalErrorHandlers(): void {
  window.addEventListener('error', event => {
    if (isShellMounted()) return
    const error = event.error
    showFailsafe(error instanceof Error ? error : typeof event.message === 'string' && event.message ? event.message : 'Uncaught error')
  })
  window.addEventListener('unhandledrejection', event => {
    if (isShellMounted()) return
    const reason = (event as PromiseRejectionEvent).reason
    showFailsafe(reason instanceof Error ? reason : typeof reason === 'string' && reason ? reason : 'Unhandled promise rejection')
  })
}
