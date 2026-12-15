import assert from 'node:assert/strict'
import test from 'node:test'
import { Script } from 'node:vm'
import ts from 'typescript'
import { launcherScript, modules } from './launcher-source.mjs'

// Regression: the System page called refreshTuning() from mounted(), and
// refreshTuning() re-rendered the pane unconditionally. mounted() ran on every
// renderPane, so the two calls fed each other forever: a perpetual microtask
// chain starved the webview's event loop and no click anywhere in the launcher
// was processed any more ("one click, then the launcher is dead").
//
// The fix has two locks, both covered here:
// - mountTuningCard() fetches once per entry into the tab (resetTuningFetch()
//   runs on tab entry), so re-renders never re-fetch;
// - refreshTuning() only redraws when the fetched state differs from what the
//   page was drawn with, and drops responses from superseded requests.

const file = modules.find(f => f.fileName === 'pages/pctuning.ts')
assert.ok(file, 'pctuning.ts is part of the launcher source')
const names = ['refreshTuning', 'mountTuningCard', 'resetTuningFetch']
const fns = file.statements.filter(node =>
  ts.isFunctionDeclaration(node) && names.includes(node.name?.text))
assert.equal(fns.length, names.length, 'the tuning fetch guards are declared')

for (const fn of fns) {
  if (fn.name?.text === 'refreshTuning') {
    assert.ok(fn.body.getText().includes('renderedTuning'),
      'refreshTuning only redraws when the tuning state actually changed (freeze guard)')
    assert.ok(fn.body.getText().includes('tuningRequest'),
      'refreshTuning drops responses from superseded requests')
  }
  if (fn.name?.text === 'mountTuningCard') {
    assert.ok(fn.body.getText().includes('tuningFetched'),
      'mountTuningCard fetches once per tab entry, not per re-render')
  }
}

// launcherScript binds `state` and `views` to the context object itself, so
// state fields live directly on the vm like the page's globals do.
function makeVm(invoke) {
  const vm = {
    tab: 'System',
    tuningState: null,
    config: { pcTuning: { enabled: false } },
    tuningRequest: 0,
    renderedTuning: null,
    tuningFetched: false,
    invoke,
    renderPane() {
      vm.renders = (vm.renders ?? 0) + 1
      if (vm.renders > 40) throw new Error('renderPane loop: the System page re-renders forever')
      vm.mounted()
    },
  }
  vm.mounted = () => vm.mountTuningCard()
  return vm
}

function build() {
  const script = new Script(launcherScript(fns.map(n => n.getText().replace(/^export /, '')).join('\n')),
    { filename: 'launcher:system-freeze' })
  return script
}

const script = build()

test('mounting the System page fetches once and never loops, even when the backend answers differently each time', async () => {
  let call = 0
  const vm = makeVm(() => Promise.resolve({ applied: call++ % 2 === 0, scheme: 'Balanced' }))
  script.runInNewContext(vm)
  vm.mountTuningCard()
  await new Promise(resolve => setTimeout(resolve, 30))
  assert.equal(vm.renders, 1, `renders: ${vm.renders}`)
  assert.ok(vm.tuningState !== null, 'the fetched state reached state.tuningState')
  assert.equal(call, 1, 'mounting again through the re-render must not re-fetch')
})

test('re-entering the tab fetches again; staying on it does not', async () => {
  let call = 0
  const vm = makeVm(() => Promise.resolve({ applied: false, scheme: 'Scheme ' + call++ }))
  script.runInNewContext(vm)
  vm.mountTuningCard()
  await new Promise(resolve => setTimeout(resolve, 30))
  const afterFirst = vm.renders
  vm.mountTuningCard()
  await new Promise(resolve => setTimeout(resolve, 30))
  assert.equal(vm.renders, afterFirst, 'a re-render while on the tab must not re-fetch')
  vm.resetTuningFetch()
  vm.mountTuningCard()
  await new Promise(resolve => setTimeout(resolve, 30))
  assert.equal(call, 2, 'a fresh tab entry fetches again')
})

test('a failing pc_tuning_state call does not loop either', async () => {
  const vm = makeVm(() => Promise.reject('mock failure'))
  script.runInNewContext(vm)
  vm.mountTuningCard()
  await new Promise(resolve => setTimeout(resolve, 30))
  assert.equal(vm.tuningState, null, 'a failure leaves the state empty instead of looping')
})
