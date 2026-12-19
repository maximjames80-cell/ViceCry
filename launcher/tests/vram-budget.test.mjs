import assert from 'node:assert/strict'
import { createContext, Script } from 'node:vm'
import test from 'node:test'
import ts from 'typescript'
import { launcherScript, statements } from './launcher-source.mjs'

// The VRAM Budget control: the 3 GB floor, the presets over the slider's
// steps, and the launch-input mapping, evaluated from the real launcher
// sources without a DOM or Tauri (same pattern as setting-save.test.mjs).

const renderNames = [
  'renderVramBudgetControl', 'syncVramControlInPlace', 'vramBudgetMaxMb', 'vramBudgetText', 'vramBudgetPresets',
]
const renderConsts = ['VRAM_BUDGET_MIN_MB', 'VRAM_BUDGET_STEP_MB', 'VRAM_BUDGET_DEFAULT_MAX_MB']
const renderParts = statements.filter(node =>
  (ts.isFunctionDeclaration(node) && renderNames.includes(node.name?.text)) ||
  (ts.isVariableStatement(node) && renderConsts.includes(node.declarationList.declarations[0].name.getText())))
assert.equal(renderParts.length, renderNames.length + renderConsts.length,
  'the VRAM Budget helpers are all named functions/constants of render.ts')
const script = new Script(launcherScript(
  renderParts.map(node => node.getText().replace(/^export\s+/gm, '')).join('\n')
    + '\n;({ min: VRAM_BUDGET_MIN_MB, step: VRAM_BUDGET_STEP_MB, widest: VRAM_BUDGET_DEFAULT_MAX_MB })',
), { filename: 'launcher:vram-render' })

function renderer(vramBytes) {
  const context = createContext({
    hardware: vramBytes == null ? null : { vramBytes },
    t: text => text,
    tx: text => text,
    esc: value => String(value).replace(/"/g, '&quot;'),
    icons: { chevron: '<svg></svg>' },
    CSS: { escape: value => value.replace(/([^a-z0-9_-])/gi, '\\$1') },
    el: id => null,
  })
  // One run: the script's completion value carries the top-level `const`
  // bindings out (they are lexical, not properties of the global).
  context.budgetConsts = script.runInContext(context)
  return context
}

test('the budget floor is 3 GB and the slider steps in 128 MB bands', () => {
  const consts = renderer(null).budgetConsts
  assert.equal(consts.min, 3072)
  assert.equal(consts.step, 128)
  assert.equal(consts.widest, 4096)
})

test('the control reaches the card and stops at 8 GB', () => {
  assert.equal(renderer(null).vramBudgetMaxMb(), 4096, 'no detected card: 4 GB')
  assert.equal(renderer(4 * (1 << 30)).vramBudgetMaxMb(), 4096, 'a 4 GB card: 4 GB')
  // 3.5 GB of a laptop card that splits memory: still the 4 GB top end.
  assert.equal(renderer(3584 * (1 << 20)).vramBudgetMaxMb(), 4096, 'a 3.5 GB card: 4 GB (floor)')
  assert.equal(renderer(8 * (1 << 30)).vramBudgetMaxMb(), 8192, 'an 8 GB card: 8 GB')
  assert.equal(renderer(24 * (1 << 30)).vramBudgetMaxMb(), 8192, 'a 24 GB card: capped at 8 GB')
})

test('every slider step to the top end is a preset the select can show', () => {
  for (const bytes of [null, 4 * (1 << 30), 6 * (1 << 30), 8 * (1 << 30)]) {
    const app = renderer(bytes)
    const { min, step } = app.budgetConsts
    const max = app.vramBudgetMaxMb()
    const presets = app.vramBudgetPresets(max).map(([mb]) => mb)
    assert.equal(presets[0], min, `${bytes}: the first preset is the 3 GB floor`)
    assert.equal(presets[presets.length - 1], max, `${bytes}: the last preset is the top end`)
    for (let mb = min; mb <= max; mb += step) {
      assert.ok(presets.includes(mb), `${bytes}: ${mb} MB is a preset`)
    }
    for (let i = 1; i < presets.length; i++) {
      assert.ok(presets[i] > presets[i - 1], `${bytes}: presets rise`)
    }
  }
})

test('the control renders the floor, the presets and the Auto state', () => {
  const app = renderer(4 * (1 << 30))
  const auto = app.renderVramBudgetControl('cardBudget', null, false)
  assert.match(auto, /<option value="" selected>/, 'Auto is the first option and selected')
  assert.match(auto, /min="3072"/, 'the slider never goes below 3 GB')
  assert.match(auto, /max="4096"/, 'the slider tops at the card')
  assert.match(auto, /value="4096"/, 'Auto rests the slider at the top')
  assert.match(auto, /is-auto/, 'the readout marks the Auto state')
  assert.match(auto, /data-option="cardBudget"/, 'the preset select saves through the option path')
  assert.match(auto, /data-vram-slider="cardBudget"/, 'the slider drives the same value')
  const chosen = app.renderVramBudgetControl('cardBudget', 3328, false)
  assert.match(chosen, /<option value="3328" selected>/, 'a chosen preset is selected')
  assert.match(chosen, /value="3328"/, 'the slider sits at the chosen budget')
  assert.doesNotMatch(chosen, /is-auto/, 'a budget is not Auto')
  // A stale config value below the floor is raised in the control, never offered.
  const raised = app.renderVramBudgetControl('cardBudget', 2048, false)
  assert.match(raised, /value="3072"/, 'a sub-floor budget renders at the floor')
})

test('the readout spells budgets in whole and fractional GB', () => {
  const app = renderer(null)
  assert.equal(app.vramBudgetText(3072), '3 GB')
  assert.equal(app.vramBudgetText(3328), '3.25 GB')
  assert.equal(app.vramBudgetText(3584), '3.5 GB')
  assert.equal(app.vramBudgetText(4096), '4 GB')
  assert.equal(app.vramBudgetText(6144), '6 GB')
})

test('a launch input maps the preset select: Auto to null, a number to MiB', async () => {
  // The settings page's handlers, against a config and a save queue.
  const settingsNames = ['handleLaunchInput', 'setLaunchOptionValue', 'refreshSettingsViewPreservingFocus']
  const settingsParts = statements.filter(node => ts.isFunctionDeclaration(node) && settingsNames.includes(node.name?.text))
  assert.equal(settingsParts.length, settingsNames.length)
  const settingsScript = new Script(launcherScript(settingsParts.map(node => node.getText()).join('\n')), { filename: 'launcher:vram-settings' })
  const launches = []
  const context = createContext({
    HTMLInputElement: class HTMLInputElement {},
    HTMLSelectElement: class HTMLSelectElement {},
    launchFields: [{ key: 'cardBudget', label: 'VRAM Budget', control: 'vram' }],
    t: text => text,
    esc: value => String(value),
    formatChoiceLabel: value => value,
    launchChoiceLabel: label => label,
    config: { launch: {} },
    tab: 'Settings',
    saveConfig(label) { launches.push(label); return Promise.resolve() },
    drawSettingsTabContent() {},
    refreshSettingsViewPreservingFocus() {},
  })
  settingsScript.runInContext(context)

  const select = value => ({ value, reportValidity: () => true })
  await context.handleLaunchInput(select(''), 'cardBudget')
  assert.equal(context.config.launch.cardBudget, null, 'the Auto preset clears the cap')
  await context.handleLaunchInput(select('3072'), 'cardBudget')
  assert.equal(context.config.launch.cardBudget, 3072, 'the 3 GB floor is a number')
  await context.handleLaunchInput(select('4096'), 'cardBudget')
  assert.equal(launches.length, 3, 'every change queued a save')
  assert.equal(context.config.launch.cardBudget, 4096, 'the top preset is a number')
})
