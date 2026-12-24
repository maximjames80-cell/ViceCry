const STORAGE_KEY = 'vicecry.christmasEvent'
const MAX_FLAKES = 128
const MAX_EXTRA = 90
const BIN_PX = 8
const MAX_BANK_PX = 6.5
const LEDGE_SELECTOR = '.top, .tabs, .panel, .card, .update-banner, .actionbar, .notice, #topbar-launch'

interface Flake {
  x: number
  y: number
  vx: number
  vy: number
  r: number
  depth: 0 | 1 | 2
  alpha: number
  phase: number
  spin: number
  spinRate: number
  life?: number
  maxLife?: number
}

interface Ledge {
  key: Element
  left: number
  top: number
  width: number
  bins: Float32Array
}

let enabled = true
let reducedMotion = false
let canvas: HTMLCanvasElement | null = null
let ctx: CanvasRenderingContext2D | null = null
let lightsEl: HTMLDivElement | null = null
let rafId: number | null = null
let observer: ResizeObserver | null = null
let lastTs = 0
let width = 0
let height = 0
let dpr = 1
let lastScan = 0

let flakes: Flake[] = []
let extra: Flake[] = []
let ledges = new Map<Element, Ledge>()

let pointerX = -9999
let pointerY = -9999
let pointerVx = 0
let pointerVy = 0
let pointerAt = 0

function readInitialPreference(): boolean {
  try {
    const saved = localStorage.getItem(STORAGE_KEY)
    if (saved === '0' || saved === 'off' || saved === 'false') return false
    if (saved === '1' || saved === 'on' || saved === 'true') return true
  } catch { /* ignore storage restrictions */ }
  return true
}

function savePreference(on: boolean): void {
  try {
    localStorage.setItem(STORAGE_KEY, on ? '1' : '0')
  } catch { /* ignore storage restrictions */ }
}

export function isChristmasEnabled(): boolean {
  return enabled
}

export function updateChristmasToggleUi(): void {
  const btn = document.getElementById('xmas-toggle') as HTMLButtonElement | null
  if (!btn) return
  btn.setAttribute('aria-pressed', String(enabled))
  const label = enabled ? 'Winter Event: ON' : 'Winter Event: OFF'
  btn.title = label
  btn.setAttribute('aria-label', label)
}

function createLights(): HTMLDivElement {
  const wrap = document.createElement('div')
  wrap.id = 'xmas-lights'
  wrap.className = 'xmas-lights'
  wrap.setAttribute('aria-hidden', 'true')
  const colors = ['gold', 'crimson', 'pine', 'ice'] as const
  const count = Math.max(12, Math.min(28, Math.floor(window.innerWidth / 56)))
  const frag = document.createDocumentFragment()
  for (let i = 0; i < count; i++) {
    const bulb = document.createElement('span')
    bulb.className = `xmas-bulb ${colors[i % colors.length]}`
    bulb.style.setProperty('--bulb-dur', `${(2.4 + (i % 5) * 0.55).toFixed(2)}s`)
    bulb.style.setProperty('--bulb-delay', `${-((i * 0.67) % 3.2).toFixed(2)}s`)
    frag.appendChild(bulb)
  }
  wrap.appendChild(frag)
  return wrap
}

function makeFlake(spawnTop = false): Flake {
  const roll = Math.random()
  const depth: 0 | 1 | 2 = roll < 0.5 ? 0 : roll < 0.85 ? 1 : 2
  const r = depth === 0 ? 1.1 + Math.random() * 1.1 : depth === 1 ? 1.9 + Math.random() * 1.4 : 3.2 + Math.random() * 2.0
  const vy = depth === 0 ? 18 + Math.random() * 16 : depth === 1 ? 30 + Math.random() * 22 : 44 + Math.random() * 24
  return {
    x: Math.random() * Math.max(1, width),
    y: spawnTop ? -r - Math.random() * 24 : Math.random() * Math.max(1, height),
    vx: (Math.random() - 0.5) * 14,
    vy,
    r,
    depth,
    alpha: depth === 0 ? 0.34 + Math.random() * 0.24 : depth === 1 ? 0.55 + Math.random() * 0.28 : 0.72 + Math.random() * 0.24,
    phase: Math.random() * Math.PI * 2,
    spin: Math.random() * Math.PI * 2,
    spinRate: (Math.random() - 0.5) * (depth === 2 ? 1.4 : 0.6),
  }
}

function resizeCanvas(): void {
  if (!canvas || !ctx) return
  dpr = Math.min(2, window.devicePixelRatio || 1)
  const box = canvas.getBoundingClientRect()
  width = Math.max(1, Math.round(box.width || window.innerWidth))
  height = Math.max(1, Math.round(box.height || window.innerHeight))
  canvas.width = Math.max(1, Math.floor(width * dpr))
  canvas.height = Math.max(1, Math.floor(height * dpr))
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0)
  const target = Math.max(48, Math.min(MAX_FLAKES, Math.floor((width * height) / 10500)))
  while (flakes.length < target) flakes.push(makeFlake(false))
  if (flakes.length > target) flakes.length = target
  scanLedges()
}

function scanLedges(): void {
  const next = new Map<Element, Ledge>()
  const nodes = document.querySelectorAll(LEDGE_SELECTOR)
  for (const el of nodes) {
    const rect = el.getBoundingClientRect()
    if (rect.width < 36 || rect.height < 14) continue
    if (rect.bottom < 0 || rect.top > height - 4 || rect.right < 0 || rect.left > width) continue
    if (rect.top < 26) continue
    const binCount = Math.max(2, Math.ceil(rect.width / BIN_PX))
    const prev = ledges.get(el)
    let bins: Float32Array
    if (prev && prev.bins.length === binCount) {
      bins = prev.bins
    } else {
      bins = new Float32Array(binCount)
      if (reducedMotion) {
        // Pre-seed a tasteful light dusting in calm reduced-motion mode
        for (let i = 1; i < binCount - 1; i++) {
          const edge = Math.min(i, binCount - 1 - i) / Math.max(1, Math.min(6, binCount / 2))
          bins[i] = Math.min(3.8, (1.4 + Math.sin(i * 0.42) * 0.8 + Math.cos(i * 0.19) * 0.5) * edge)
        }
      }
    }
    next.set(el, { key: el, left: rect.left, top: rect.top, width: rect.width, bins })
  }
  ledges = next
}

function spawnBurst(cx: number, cy: number, count: number, speed = 120): void {
  for (let i = 0; i < count; i++) {
    if (extra.length >= MAX_EXTRA) extra.shift()
    const angle = Math.random() * Math.PI * 2
    const mag = (0.28 + Math.random() * 0.9) * speed
    extra.push({
      x: cx + (Math.random() - 0.5) * 10,
      y: cy + (Math.random() - 0.5) * 10,
      vx: Math.cos(angle) * mag,
      vy: Math.sin(angle) * mag - 28,
      r: 1.4 + Math.random() * 2.4,
      depth: Math.random() < 0.25 ? 2 : 1,
      alpha: 0.88,
      phase: Math.random() * Math.PI * 2,
      spin: Math.random() * Math.PI * 2,
      spinRate: (Math.random() - 0.5) * 4.2,
      life: 0,
      maxLife: 0.9 + Math.random() * 0.85,
    })
  }
}

function brushLedges(px: number, py: number, vx: number, vy: number): void {
  const speed = Math.hypot(vx, vy)
  if (speed < 20) return
  for (const ledge of ledges.values()) {
    if (py < ledge.top - 22 || py > ledge.top + 20) continue
    if (px < ledge.left - 18 || px > ledge.left + ledge.width + 18) continue
    const start = Math.max(0, Math.floor((px - 22 - ledge.left) / BIN_PX))
    const end = Math.min(ledge.bins.length - 1, Math.ceil((px + 22 - ledge.left) / BIN_PX))
    for (let i = start; i <= end; i++) {
      const amount = ledge.bins[i]
      if (amount > 0.35) {
        const take = Math.min(amount, 0.9 + Math.random() * 1.4)
        ledge.bins[i] = Math.max(0, amount - take)
        if (Math.random() < 0.65 && extra.length < MAX_EXTRA) {
          extra.push({
            x: ledge.left + i * BIN_PX + BIN_PX * 0.5,
            y: ledge.top - amount * 0.6,
            vx: vx * 0.16 + (Math.random() - 0.5) * 40,
            vy: Math.min(-18, vy * 0.08) - Math.random() * 34,
            r: 1.2 + Math.random() * 1.4,
            depth: 0,
            alpha: 0.78,
            phase: Math.random() * Math.PI * 2,
            spin: 0,
            spinRate: 0,
            life: 0,
            maxLife: 0.8 + Math.random() * 0.65,
          })
        }
      }
    }
  }
}

function depositOnLedge(ledge: Ledge, x: number, amount: number): void {
  const idx = Math.floor((x - ledge.left) / BIN_PX)
  if (idx < 0 || idx >= ledge.bins.length) return
  ledge.bins[idx] = Math.min(MAX_BANK_PX, ledge.bins[idx] + amount)
  // Light diffusion so snowbanks stay pillowy and smooth
  if (idx > 0 && ledge.bins[idx] - ledge.bins[idx - 1] > 1.3) {
    const share = (ledge.bins[idx] - ledge.bins[idx - 1]) * 0.28
    ledge.bins[idx] -= share
    ledge.bins[idx - 1] += share
  }
  if (idx + 1 < ledge.bins.length && ledge.bins[idx] - ledge.bins[idx + 1] > 1.3) {
    const share = (ledge.bins[idx] - ledge.bins[idx + 1]) * 0.28
    ledge.bins[idx] -= share
    ledge.bins[idx + 1] += share
  }
}

function drawCrystal(c: CanvasRenderingContext2D, x: number, y: number, r: number, spin: number, alpha: number): void {
  c.save()
  c.translate(x, y)
  c.rotate(spin)
  c.strokeStyle = `rgba(232, 245, 255, ${alpha.toFixed(3)})`
  c.lineWidth = Math.max(0.9, r * 0.24)
  c.lineCap = 'round'
  for (let i = 0; i < 3; i++) {
    c.beginPath()
    c.moveTo(-r, 0)
    c.lineTo(r, 0)
    c.stroke()
    c.rotate(Math.PI / 3)
  }
  c.restore()
}

function drawSnowbanks(c: CanvasRenderingContext2D): void {
  for (const ledge of ledges.values()) {
    let any = false
    for (let i = 0; i < ledge.bins.length; i++) {
      if (ledge.bins[i] > 0.25) { any = true; break }
    }
    if (!any) continue
    c.save()
    c.beginPath()
    const baseY = ledge.top + 1
    c.moveTo(ledge.left, baseY)
    for (let i = 0; i < ledge.bins.length; i++) {
      const x = ledge.left + i * BIN_PX + BIN_PX * 0.5
      const h = ledge.bins[i]
      if (i === 0) {
        c.lineTo(x, baseY - h)
      } else {
        const px = ledge.left + (i - 1) * BIN_PX + BIN_PX * 0.5
        const ph = ledge.bins[i - 1]
        c.quadraticCurveTo(px, baseY - ph, (px + x) * 0.5, baseY - (ph + h) * 0.5)
      }
    }
    const lastX = ledge.left + ledge.width
    c.lineTo(lastX, baseY - ledge.bins[ledge.bins.length - 1] * 0.4)
    c.lineTo(lastX, baseY)
    c.closePath()
    const grad = c.createLinearGradient(0, baseY - MAX_BANK_PX, 0, baseY)
    grad.addColorStop(0, 'rgba(246, 251, 255, 0.92)')
    grad.addColorStop(1, 'rgba(198, 224, 248, 0.72)')
    c.fillStyle = grad
    c.fill()
    c.strokeStyle = 'rgba(255, 255, 255, 0.55)'
    c.lineWidth = 0.75
    c.stroke()
    c.restore()
  }
}

function renderStaticCalm(): void {
  if (!ctx) return
  ctx.clearRect(0, 0, width, height)
  drawSnowbanks(ctx)
  for (let i = 0; i < Math.min(28, flakes.length); i++) {
    const f = flakes[i]
    if (f.depth === 2) drawCrystal(ctx, f.x, f.y, f.r, f.spin, f.alpha * 0.55)
    else {
      ctx.fillStyle = `rgba(235, 246, 255, ${(f.alpha * 0.55).toFixed(3)})`
      ctx.beginPath()
      ctx.arc(f.x, f.y, f.r, 0, Math.PI * 2)
      ctx.fill()
    }
  }
}

function tick(ts: number): void {
  if (!enabled || !ctx) {
    rafId = null
    return
  }
  if (document.hidden) {
    rafId = null
    return
  }
  const dt = lastTs ? Math.min(0.05, (ts - lastTs) / 1000) : 0.016
  lastTs = ts
  if (ts - lastScan > 480) {
    lastScan = ts
    scanLedges()
  }
  const time = ts * 0.001
  const gustActive = performance.now() - pointerAt < 260
  const wind = Math.sin(time * 0.45) * 14

  ctx.clearRect(0, 0, width, height)
  drawSnowbanks(ctx)

  for (let i = 0; i < flakes.length; i++) {
    const f = flakes[i]
    const prevY = f.y
    const sway = Math.sin(time * (0.9 + f.depth * 0.28) + f.phase) * (10 + f.depth * 7)
    let ax = (wind + sway - f.vx) * 1.4
    if (gustActive) {
      const dx = f.x - pointerX
      const dy = f.y - pointerY
      const distSq = dx * dx + dy * dy
      if (distSq < 110 * 110 && distSq > 1) {
        const dist = Math.sqrt(distSq)
        const falloff = 1 - dist / 110
        ax += (pointerVx * 0.42 + (dx / dist) * 180) * falloff
        f.vy += (pointerVy * 0.1 + (dy / dist) * 48) * falloff * dt
      }
    }
    f.vx = Math.max(-160, Math.min(160, f.vx + ax * dt))
    const targetVy = f.depth === 0 ? 22 : f.depth === 1 ? 38 : 54
    f.vy += (targetVy - f.vy) * Math.min(1, dt * 1.5)
    f.x += f.vx * dt
    f.y += f.vy * dt
    f.spin += f.spinRate * dt

    if (f.x < -12) f.x = width + 10
    if (f.x > width + 12) f.x = -10

    // Settle softly onto visible element ledges
    let landed = false
    if (f.vy > 0) {
      for (const ledge of ledges.values()) {
        if (f.x < ledge.left + 2 || f.x > ledge.left + ledge.width - 2) continue
        if (prevY <= ledge.top && f.y >= ledge.top) {
          if (Math.random() < 0.72) {
            depositOnLedge(ledge, f.x, f.depth === 2 ? 0.95 : f.depth === 1 ? 0.65 : 0.4)
            flakes[i] = makeFlake(true)
            landed = true
            break
          }
        }
      }
    }
    if (landed) continue
    if (f.y > height + 10) {
      flakes[i] = makeFlake(true)
      continue
    }

    if (f.depth === 2) {
      drawCrystal(ctx, f.x, f.y, f.r, f.spin, f.alpha)
    } else {
      ctx.fillStyle = `rgba(232, 245, 255, ${f.alpha.toFixed(3)})`
      ctx.beginPath()
      ctx.arc(f.x, f.y, f.r, 0, Math.PI * 2)
      ctx.fill()
    }
  }

  // Render burst & brushed snow particles
  for (let i = extra.length - 1; i >= 0; i--) {
    const p = extra[i]
    p.life = (p.life ?? 0) + dt
    const maxLife = p.maxLife ?? 1
    if (p.life >= maxLife) {
      extra.splice(i, 1)
      continue
    }
    p.vx *= Math.pow(0.28, dt)
    p.vy += 88 * dt
    p.x += p.vx * dt
    p.y += p.vy * dt
    p.spin += p.spinRate * dt
    const fade = 1 - p.life / maxLife
    if (p.depth === 2) drawCrystal(ctx, p.x, p.y, p.r, p.spin, p.alpha * fade)
    else {
      ctx.fillStyle = `rgba(242, 249, 255, ${(p.alpha * fade).toFixed(3)})`
      ctx.beginPath()
      ctx.arc(p.x, p.y, p.r, 0, Math.PI * 2)
      ctx.fill()
    }
  }

  rafId = requestAnimationFrame(tick)
}

function onPointerMove(e: PointerEvent): void {
  const now = performance.now()
  const dt = Math.max(8, now - pointerAt) / 1000
  if (pointerAt > 0) {
    pointerVx = Math.max(-700, Math.min(700, (e.clientX - pointerX) / dt))
    pointerVy = Math.max(-700, Math.min(700, (e.clientY - pointerY) / dt))
  }
  pointerX = e.clientX
  pointerY = e.clientY
  pointerAt = now
  if (enabled && !reducedMotion) brushLedges(pointerX, pointerY, pointerVx, pointerVy)
}

function onPointerDown(e: PointerEvent): void {
  if (!enabled || reducedMotion) return
  spawnBurst(e.clientX, e.clientY, 16, 118)
}

function onVisibility(): void {
  if (!enabled || reducedMotion) return
  if (document.hidden && rafId !== null) {
    cancelAnimationFrame(rafId)
    rafId = null
  } else if (!document.hidden && rafId === null) {
    lastTs = 0
    rafId = requestAnimationFrame(tick)
  }
}

function mount(): void {
  if (!canvas) {
    canvas = document.createElement('canvas')
    canvas.id = 'xmas-snow-canvas'
    canvas.className = 'xmas-snow-canvas'
    canvas.setAttribute('aria-hidden', 'true')
    document.body.appendChild(canvas)
    ctx = canvas.getContext('2d')
  }
  if (!lightsEl) {
    lightsEl = createLights()
    document.body.appendChild(lightsEl)
  }
  resizeCanvas()
  if (!observer) {
    observer = new ResizeObserver(() => scanLedges())
    const frame = document.getElementById('app-frame')
    if (frame) observer.observe(frame)
  }
  window.addEventListener('resize', resizeCanvas, { passive: true })
  window.addEventListener('scroll', scanLedges, { passive: true, capture: true })
  window.addEventListener('pointermove', onPointerMove, { passive: true })
  window.addEventListener('pointerdown', onPointerDown, { passive: true })
  document.addEventListener('visibilitychange', onVisibility)

  if (reducedMotion) {
    renderStaticCalm()
  } else if (rafId === null) {
    lastTs = 0
    rafId = requestAnimationFrame(tick)
  }
}

function unmount(): void {
  if (rafId !== null) {
    cancelAnimationFrame(rafId)
    rafId = null
  }
  window.removeEventListener('resize', resizeCanvas)
  window.removeEventListener('scroll', scanLedges, true)
  window.removeEventListener('pointermove', onPointerMove)
  window.removeEventListener('pointerdown', onPointerDown)
  document.removeEventListener('visibilitychange', onVisibility)
  observer?.disconnect()
  observer = null
  canvas?.remove()
  canvas = null
  ctx = null
  lightsEl?.remove()
  lightsEl = null
  flakes = []
  extra = []
  ledges.clear()
}

export function setChristmasEnabled(on: boolean, persist = true): void {
  enabled = on
  if (persist) {
    savePreference(on)
    if (on) reducedMotion = false
  }
  document.documentElement.dataset.christmas = on ? 'on' : 'off'
  updateChristmasToggleUi()
  if (on) mount()
  else unmount()
}

export function toggleChristmas(): void {
  setChristmasEnabled(!enabled, true)
}

export function initChristmas(): void {
  const prefersReduced = !!window.matchMedia?.('(prefers-reduced-motion: reduce)').matches
  let hasSaved = false
  try { hasSaved = localStorage.getItem(STORAGE_KEY) !== null } catch { /* ignore */ }
  reducedMotion = prefersReduced && !hasSaved
  enabled = readInitialPreference()
  setChristmasEnabled(enabled, false)
}
