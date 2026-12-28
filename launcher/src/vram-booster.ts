import { invoke } from '@tauri-apps/api/core'
import { t } from './i18n'
import { esc } from './ui'

interface GpuProcess {
  pid: number
  name: string
  dedicatedMb: number
  sharedMb: number
  protected: boolean
  isSelf: boolean
  trimmed: boolean
  suspended: boolean
}

interface BoosterStatus {
  supported: boolean
  processes: GpuProcess[]
  dedicatedTotalMb: number
  sharedTotalMb: number
  trimmedCount: number
  suspendedCount: number
  gpuPreference: string | null
  adapter: string | null
  dedicatedVramMb: number | null
}

let status: BoosterStatus | null = null
let selected = new Set<number>()
let suspendOptIn = false
let busy = false
let message = ''
let loading = false

const mb = (value: number) => t('{0} MiB', Math.round(value))

export function renderVramBooster(): string {
  const s = status
  const rows = s?.processes ?? []
  const pinned = !!s?.gpuPreference && /GpuPreference=2/.test(s.gpuPreference)
  const adapter = s?.adapter ? esc(s.adapter) : '—'
  const vram = s?.dedicatedVramMb ? t('{0} MiB', s.dedicatedVramMb) : '—'
  const list = !s
    ? '<p class="runtime-detail">' + esc(t('Reading GPU memory users…')) + '</p>'
    : !s.supported
      ? '<p class="runtime-detail">' + esc(t('The VRAM Booster is available on Windows only.')) + '</p>'
      : rows.length === 0
        ? '<p class="runtime-detail">' + esc(t('No process currently reports GPU memory.')) + '</p>'
        : '<table class="vb-table"><thead><tr><th></th><th>' + esc(t('App')) + '</th><th>PID</th><th>' + esc(t('Dedicated')) + '</th><th>' + esc(t('Shared')) + '</th><th>' + esc(t('State')) + '</th></tr></thead><tbody>'
          + rows.map(p => {
            const state = p.suspended ? t('Paused') : p.trimmed ? t('Efficiency mode') : p.protected ? t('Protected') : ''
            const box = p.protected
              ? '<span class="vb-lock" title="' + esc(t('Protected system process')) + '">🔒</span>'
              : '<input type="checkbox" data-vb-pid="' + p.pid + '"' + (selected.has(p.pid) ? ' checked' : '') + ' aria-label="' + esc(p.name) + '">'
            return '<tr class="' + (p.protected ? 'vb-protected' : '') + '"><td>' + box + '</td><td>' + esc(p.name) + (p.isSelf ? ' (' + esc(t('this launcher')) + ')' : '') + '</td><td>' + p.pid + '</td><td>' + esc(mb(p.dedicatedMb)) + '</td><td>' + esc(mb(p.sharedMb)) + '</td><td>' + esc(state) + '</td></tr>'
          }).join('')
          + '</tbody></table>'
  return '<section class="card vb-card" id="vram-booster" aria-labelledby="vb-heading">'
    + '<div class="card-head"><h2 class="card-title" id="vb-heading">' + esc(t('VRAM Booster / GPU Focus Mode')) + '</h2>'
    + '<button type="button" class="btn sm ghost" data-vb="refresh">' + esc(t('Refresh')) + '</button></div>'
    + '<p class="runtime-detail">' + esc(t('Graphics adapter')) + ': <b>' + adapter + '</b> · ' + esc(t('Dedicated VRAM')) + ': <b>' + esc(vram) + '</b></p>'
    + '<p class="vb-explain">' + esc(t('Efficiency Mode lowers background CPU load and trimming the working set frees RAM. Dedicated VRAM held by an app such as Chrome, Discord or Steam is only really released when that app is minimized, paused, or its hardware acceleration is closed. Nothing here is ever closed or ended.')) + '</p>'
    + list
    + '<label class="vb-suspend"><input type="checkbox" data-vb="suspend"' + (suspendOptIn ? ' checked' : '') + '> ' + esc(t('Also pause the selected apps (optional). Paused apps are resumed automatically on restore, when the game exits and when the launcher closes.')) + '</label>'
    + '<div class="vb-actions">'
    + '<button type="button" class="btn" data-vb="focus"' + (busy || selected.size === 0 ? ' disabled' : '') + '>' + esc(t('Enable Focus Mode')) + '</button>'
    + '<button type="button" class="btn ghost" data-vb="restore"' + (busy || !s?.trimmedCount ? ' disabled' : '') + '>' + esc(t('Restore everything')) + '</button>'
    + '<button type="button" class="btn ghost" data-vb="pin"' + (busy || !s?.supported ? ' disabled' : '') + '>' + esc(pinned ? t('Remove high-performance GPU pin') : t('Pin vicecry.exe to the high-performance GPU')) + '</button>'
    + '</div>'
    + (message ? '<p class="runtime-detail" role="status">' + esc(message) + '</p>' : '')
    + '</section>'
}

async function refresh(): Promise<void> {
  if (loading) return
  loading = true
  try {
    status = await invoke<BoosterStatus>('vram_booster_status')
  } catch (error) {
    message = String(error)
  } finally {
    loading = false
  }
  redraw()
}

function redraw(): void {
  const host = document.getElementById('vram-booster')
  if (!host) return
  const wrap = document.createElement('div')
  wrap.innerHTML = renderVramBooster()
  const next = wrap.firstElementChild
  if (next) {
    host.replaceWith(next)
    wireVramBooster()
  }
}

export function wireVramBooster(): void {
  const host = document.getElementById('vram-booster')
  if (!host) return
  if (!status && !loading) void refresh()
  host.querySelectorAll<HTMLInputElement>('input[data-vb-pid]').forEach(input => {
    input.onchange = () => {
      const pid = Number(input.dataset.vbPid)
      if (input.checked) selected.add(pid)
      else selected.delete(pid)
      redraw()
    }
  })
  const suspend = host.querySelector<HTMLInputElement>('input[data-vb="suspend"]')
  if (suspend) suspend.onchange = () => { suspendOptIn = suspend.checked }
  host.querySelectorAll<HTMLButtonElement>('button[data-vb]').forEach(button => {
    button.onclick = async () => {
      const action = button.dataset.vb
      if (action === 'refresh') { void refresh(); return }
      busy = true
      try {
        if (action === 'focus') {
          const n = await invoke<number>('vram_booster_focus', { request: { pids: [...selected], suspend: suspendOptIn } })
          message = t('Focus Mode applied to {0} app(s).', n)
          selected.clear()
        } else if (action === 'restore') {
          const n = await invoke<number>('vram_booster_restore')
          message = t('Restored {0} app(s).', n)
        } else if (action === 'pin') {
          const pinned = !!status?.gpuPreference && /GpuPreference=2/.test(status.gpuPreference)
          await invoke('vram_booster_gpu_preference', { highPerformance: !pinned })
          message = pinned ? t('GPU pin removed.') : t('vicecry.exe is pinned to the high-performance GPU.')
        }
      } catch (error) {
        message = String(error)
      } finally {
        busy = false
      }
      status = null
      void refresh()
    }
  })
}
