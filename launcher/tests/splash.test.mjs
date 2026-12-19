import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { Script } from 'node:vm'
import ts from 'typescript'
import { launcherScript, statements } from './launcher-source.mjs'

const read = file => readFileSync(new URL(file, import.meta.url), 'utf8')

// Extract the pure dismissal gate without loading the splash module's web
// dependencies (i18n/sound/state) into Node.
const gateNode = statements.find(node => ts.isFunctionDeclaration(node) && node.name?.text === 'splashDismissAllowed')
assert.ok(gateNode, 'splashDismissAllowed exists as a top-level declaration')
const script = new Script(launcherScript(gateNode.getText()), { filename: 'launcher:splash' })
const scope = {}
script.runInNewContext(scope)
const { splashDismissAllowed } = scope

test('the splash never dismisses before the shell is mounted behind it', () => {
  // Click-skip before the shell exists must not reveal an empty window.
  assert.equal(splashDismissAllowed(false, true, false), false)
  assert.equal(splashDismissAllowed(false, false, false), false)
  // Entrance done without readiness: hold.
  assert.equal(splashDismissAllowed(false, true, false), false)
  // Ready but the entrance is still playing and nobody skipped: hold.
  assert.equal(splashDismissAllowed(true, false, false), false)
  // Ready plus entrance done (or skipped): dismiss exactly once.
  assert.equal(splashDismissAllowed(true, true, false), true)
  assert.equal(splashDismissAllowed(true, true, true), false)
})

test('index.html ships the static splash so it paints before any JavaScript', () => {
  const html = read('../index.html')
  assert.ok(html.includes('<link rel="stylesheet" href="/splash.css">'), 'splash.css is linked')
  assert.ok(html.includes('<div id="splash" class="splash"'), 'static splash node exists')
  assert.ok(html.includes('class="splash-wordmark"'), 'wordmark is present without JS')
  const letters = [...html.matchAll(/--vc-letter: \d+">[^<]/g)].length
  assert.equal(letters, 7, 'VICECRY has seven animated letters')
  // No inline handlers (the CSP only allows self scripts and inline styles).
  assert.ok(!html.includes('onclick='), 'no inline event handlers')
  assert.ok(html.includes('<div id="app"></div>'), 'app root exists behind the splash')
})

test('splash styles live once, in public/splash.css, and know the preparing state', () => {
  const css = read('../public/splash.css')
  assert.ok(css.includes('.splash {'), 'core splash rule')
  assert.ok(css.includes('.splash.is-waiting'), 'preparing state is styled')
  assert.ok(css.includes('html[data-animations=\'off\'] .splash-hint'), 'animations-off fallback')
  assert.ok(css.includes('vc-splash-letter'), 'letter animation survives the move')
  const vice = read('../src/vice.css')
  assert.ok(!vice.includes('.splash {'), 'vice.css no longer duplicates splash styles')
})

test('failsafe and splash wiring keeps an empty window impossible', () => {
  const splash = read('../src/splash.ts')
  assert.ok(splash.includes("splash?.classList.add('is-waiting')"), 'skip before ready holds the splash')
  assert.ok(!splash.includes('notifySplashReady'), 'old ready name is gone')
  assert.ok(splash.includes('export { isShellMounted'), 'mounted flag is queryable')

  const failsafe = read('../src/failsafe.ts')
  assert.ok(failsafe.includes('notifyShellMounted()'), 'the card dismisses the splash')
  assert.ok(failsafe.includes('armBootWatchdog'), 'startup watchdog exists')
  assert.ok(failsafe.includes("window.addEventListener('unhandledrejection'"), 'rejection safety net')

  const main = read('../src/main.ts')
  assert.ok(main.includes('installGlobalErrorHandlers()'), 'error handlers are armed')
  assert.ok(main.includes('armBootWatchdog()'), 'watchdog is armed at boot')
  assert.ok(main.includes('prefetchLocale()'), 'locale chunk is warmed during the splash')
  assert.ok(main.includes('notifyShellMounted()'), 'the shell reports itself to the splash')
  assert.ok(main.includes('showFailsafe(error)'), 'bootstrap failure paints the card')
  assert.ok(!main.includes("if (!el('notice')) mountShell()"), 'the old blind re-mount is gone')
})
