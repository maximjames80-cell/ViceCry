import { createDesktopShortcut, removeDesktopShortcut, type CreateShortcutResult, type RemoveShortcutResult } from '../api/launcherShell'
import { flashSaved, setNotice } from '../feedback'
import { t } from '../i18n'
import { applyAnimationsPref } from '../palette'
import { saveConfig } from '../persistence'
import { el, tx } from '../render'
import { getSoundPrefs } from '../sound'
import { state } from '../state'
import { renderSwitch } from '../ui'
import { views } from '../views'

let savingWindowState: boolean | undefined
let savingAnimations: boolean | undefined
let editingShortcut = false
let shortcutError: typeof state.notice

export function renderLauncherRows(): string {
  const checked = savingWindowState ?? state.config.rememberWindowState ?? true
  const anims = savingAnimations ?? state.config.animations ?? true
  const sounds = getSoundPrefs()
  const disabled = editingShortcut ? ' disabled' : ''
  return `
    <div class="setting-row" data-row-key="rememberWindowState">
      <div class="setting-info">
        <label class="setting-label" for="launcher-rememberWindowState">${tx('Remember window size and maximized state')}</label>
      </div>
      <div class="setting-control-cell">
        ${renderSwitch('launcher', 'rememberWindowState', 'Remember window size and maximized state', checked, savingWindowState !== undefined)}
      </div>
    </div>
    <div class="setting-row" data-row-key="animations">
      <div class="setting-info">
        <label class="setting-label" for="launcher-animations">${tx('Animations')}</label>
        <p class="setting-desc">${tx('Motion for panels, menus and highlights. Turn off for maximum stability or on slow machines.')}</p>
      </div>
      <div class="setting-control-cell">
        ${renderSwitch('launcher', 'animations', 'Animations', anims, savingAnimations !== undefined)}
      </div>
    </div>
    <div class="setting-row" data-row-key="soundEnabled">
      <div class="setting-info">
        <label class="setting-label" for="launcher-soundEnabled">${tx('Interface sounds')}</label>
        <p class="setting-desc">${tx('Hover and click sounds in the launcher. Turn off for a silent launcher.')}</p>
      </div>
      <div class="setting-control-cell">
        ${renderSwitch('launcher', 'soundEnabled', 'Interface sounds', sounds.enabled)}
      </div>
    </div>
    <div class="setting-row" data-row-key="soundVolume">
      <div class="setting-info">
        <label class="setting-label" for="launcher-soundVolume">${tx('Sound volume')}</label>
        <p class="setting-desc">${tx('How loud interface sounds play.')}</p>
      </div>
      <div class="setting-control-cell volume-control">
        <input type="range" id="launcher-soundVolume" data-launcher="soundVolume" min="0" max="100" step="5"
          value="${Math.round(sounds.volume * 100)}" aria-label="${tx('Sound volume')}">
        <span class="slider-readout" id="launcher-soundVolume-readout">${Math.round(sounds.volume * 100)}%</span>
      </div>
    </div>
    ${state.boot?.platform?.shortcut === false ? '' : `<div class="setting-row" data-row-key="desktopShortcut">
      <div class="setting-info">
        <span class="setting-label" id="shortcut-label">${tx('Desktop shortcut')}</span>
        <p class="setting-desc">${tx('One click starts the game with these settings, without opening the launcher.')}</p>
      </div>
      <div class="setting-control-cell shortcut-actions" role="group" aria-labelledby="shortcut-label">
        <button type="button" class="btn sm" id="shortcut-create" data-shortcut="create"${disabled}>${tx('Create shortcut')}</button>
        <button type="button" class="btn sm ghost" id="shortcut-remove" data-shortcut="remove"${disabled}>${tx('Remove shortcut')}</button>
      </div>
    </div>`}`
}

export async function setWindowPreference(input: HTMLInputElement, value = input.checked): Promise<void> {
  if (state.updateInstalling || savingWindowState !== undefined) return
  savingWindowState = value
  input.disabled = true
  try {
    await saveConfig(undefined, { key: 'rememberWindowState', value }, async () => {
      // The row may have been rebuilt by search or a background refresh.
      const current = el<HTMLInputElement>('launcher-rememberWindowState') ?? input
      await setWindowPreference(current, value)
      views.refreshSettingsViewPreservingFocus()
    })
    flashSaved(t('Saved'))
  } catch {
    // The shared queue reports the error and leaves the committed value intact.
  } finally {
    savingWindowState = undefined
    const current = el<HTMLInputElement>('launcher-rememberWindowState')
    if (current) {
      current.checked = state.config.rememberWindowState ?? true
      current.disabled = false
      if (document.activeElement === document.body) current.focus({ preventScroll: true })
    }
  }
}

export async function setAnimationsPreference(input: HTMLInputElement, value = input.checked): Promise<void> {
  if (state.updateInstalling || savingAnimations !== undefined) return
  savingAnimations = value
  input.disabled = true
  applyAnimationsPref(value)
  try {
    await saveConfig(t('Animations'), { key: 'animations', value }, async () => {
      const current = el<HTMLInputElement>('launcher-animations') ?? input
      await setAnimationsPreference(current, value)
      views.refreshSettingsViewPreservingFocus()
    })
    flashSaved(t('Saved'))
  } catch {
    applyAnimationsPref(state.config.animations ?? true)
  } finally {
    savingAnimations = undefined
    const current = el<HTMLInputElement>('launcher-animations')
    if (current) {
      current.checked = state.config.animations ?? true
      current.disabled = false
      if (document.activeElement === document.body) current.focus({ preventScroll: true })
    }
  }
}

function shortcutMessage(result: CreateShortcutResult | RemoveShortcutResult): string {
  switch (result) {
    case 'created': return t('Shortcut "VICECRY" created on the desktop')
    case 'updated': return t('Shortcut "VICECRY" updated on the desktop')
    case 'removed': return t('Desktop shortcut removed')
    case 'absent': return t('No quick-play shortcut found')
  }
}

export async function editShortcut(action: string, flush: () => Promise<void>): Promise<void> {
  if (state.boot?.platform?.shortcut === false || editingShortcut || state.updateInstalling || (action !== 'create' && action !== 'remove')) return
  const revision = state.updateRevision
  const disable = (disabled: boolean) => {
    editingShortcut = disabled
    for (const btn of document.querySelectorAll<HTMLButtonElement>('[data-shortcut]')) btn.disabled = disabled
  }
  disable(true)
  el('shortcut-toast')?.remove()
  if (shortcutError && state.notice === shortcutError) setNotice()
  try {
    if (action === 'create') await flush()
    if (state.updateInstalling || revision !== state.updateRevision) return
    const result = await (action === 'create' ? createDesktopShortcut() : removeDesktopShortcut())
    const toast = document.createElement('div')
    toast.id = 'shortcut-toast'
    toast.setAttribute('role', 'status')
    document.body.append(toast)
    toast.textContent = shortcutMessage(result)
    window.setTimeout(() => toast.remove(), 3200)
  } catch (error) {
    setNotice(error, true)
    shortcutError = state.notice
    el('notice')?.scrollIntoView({ block: 'nearest' })
  } finally {
    disable(false)
    if (document.activeElement === document.body) el('shortcut-' + action)?.focus({ preventScroll: true })
  }
}
