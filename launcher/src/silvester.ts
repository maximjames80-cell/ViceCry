const STORAGE_KEY = 'vicecry.silvesterTheme'
const MAX_PARTICLES = 900
const MAX_SMOKE = 120
const MAX_ROCKETS = 6
const FOV = 460
const GRAVITY = 210
const AMBIENT_FIRST_MS = 1800
const AMBIENT_MIN_MS = 4500
const AMBIENT_MAX_MS = 7500

type BurstStyle = 'peony' | 'willow' | 'chrysanthemum' | 'double-ring' | 'palm'

interface Palette {
  core: [number, number, number]
  mid: [number, number, number]
  ember: [number, number, number]
}

// Curated luxury midnight-sky palettes — no garish neon purples or pinks.
const PALETTES: readonly Palette[] = [
  { core: [255, 248, 228], mid: [236, 200, 126], ember: [158, 112, 46] }, // champagne gold
  { core: [255, 250, 238], mid: [240, 186, 114], ember: [164, 92, 40] },  // warm amber & ivory
  { core: [255, 244, 240], mid: [216, 98, 102], ember: [122, 42, 50] },   // refined ruby
  { core: [242, 250, 255], mid: [152, 204, 236], ember: [64, 108, 148] }, // ice blue & silver
  { core: [242, 255, 248], mid: [120, 196, 158], ember: [44, 104, 78] },  // subtle emerald
]

interface Rocket {
  x: number
  y: number
  z: number
  vx: number
  vy: number
  vz: number
  targetY: number
  style: BurstStyle
  palette: Palette
  age: number
  maxAge: number
  trail: Array<{ x: number; y: number; z: number; alpha: number }>
  smokeTimer: number
}

interface Particle {
  x: number
  y: number
  z: number
  vx: number
  vy: number
  vz: number
  age: number
  life: number
  drag: number
  gravityScale: number
  size: number
  color: Palette
  crackle: boolean
  isSecondary: boolean
  trailLen: number
  prevX: number
  prevY: number
  prevZ: number
  flickerPhase: number
}

interface SmokePuff {
  x: number
  y: number
  z: number
  vx: number
  vy: number
  age: number
  life: number
  size: number
}

interface SkyFlash {
  x: number
  y: number
  z: number
  rgb: [number, number, number]
  age: number
  life: number
  radius: number
}

interface Building {
  xFrac: number
  wFrac: number
  hPx: number
  hasSpire: boolean
  litWindows: Array<{ rx: number; ry: number; alpha: number }>
}

interface Star {
  x: number
  y: number
  r: number
  phase: number
  speed: number
}

let enabled = true
let gameRunning = false
let canvas: HTMLCanvasElement | null = null
let ctx: CanvasRenderingContext2D | null = null
let rafId: number | null = null
let ambientTimer: number | null = null
let lastFrameMs = 0
let width = 0
let height = 0
let dpr = 1

let rockets: Rocket[] = []
let particles: Particle[] = []
let smoke: SmokePuff[] = []
let flashes: SkyFlash[] = []
let stars: Star[] = []
let skyline: Building[] = []

function readSavedPreference(): boolean {
  try {
    const saved = globalThis.localStorage?.getItem(STORAGE_KEY)
    if (saved === '0' || saved === 'off' || saved === 'false') return false
  } catch { /* ignore storage restrictions */ }
  return true
}

function savePreference(value: boolean): void {
  try {
    globalThis.localStorage?.setItem(STORAGE_KEY, value ? 'on' : 'off')
  } catch { /* ignore storage restrictions */ }
}

function reducedMotion(): boolean {
  return !!globalThis.matchMedia?.('(prefers-reduced-motion: reduce)').matches
}

export function isSilvesterEnabled(): boolean {
  return enabled
}

function rand(min: number, max: number): number {
  return min + Math.random() * (max - min)
}

function pick<T>(list: readonly T[]): T {
  return list[Math.floor(Math.random() * list.length)]
}

function mixRgb(a: [number, number, number], b: [number, number, number], t: number): [number, number, number] {
  const k = Math.max(0, Math.min(1, t))
  return [
    Math.round(a[0] + (b[0] - a[0]) * k),
    Math.round(a[1] + (b[1] - a[1]) * k),
    Math.round(a[2] + (b[2] - a[2]) * k),
  ]
}

function coolingColor(palette: Palette, progress: number): [number, number, number] {
  if (progress < 0.22) return mixRgb(palette.core, palette.mid, progress / 0.22)
  return mixRgb(palette.mid, palette.ember, (progress - 0.22) / 0.78)
}

function project(x: number, y: number, z: number): { sx: number; sy: number; scale: number } | null {
  const depth = z + FOV * 0.15
  if (depth <= 20) return null
  const scale = FOV / depth
  return {
    sx: width * 0.5 + x * scale,
    sy: height * 0.54 + y * scale,
    scale,
  }
}

function screenToWorld(sx: number, sy: number, z: number): { x: number; y: number; z: number } {
  const depth = z + FOV * 0.15
  const inv = depth / FOV
  return {
    x: (sx - width * 0.5) * inv,
    y: (sy - height * 0.54) * inv,
    z,
  }
}

function buildSkyline(): void {
  skyline = []
  let x = -0.02
  while (x < 1.03) {
    const w = rand(0.024, 0.068)
    const centerDist = Math.abs(x + w * 0.5 - 0.5)
    const hPx = (centerDist < 0.24 ? rand(48, 118) : rand(26, 78))
    const hasSpire = hPx > 86 && Math.random() > 0.52
    const litWindows: Array<{ rx: number; ry: number; alpha: number }> = []
    const cols = Math.max(2, Math.floor(w * 90))
    const rows = Math.max(2, Math.floor(hPx / 12))
    for (let c = 0; c < cols; c++) {
      for (let r = 0; r < rows; r++) {
        if (Math.random() < 0.12) {
          litWindows.push({
            rx: (c + 0.5) / cols,
            ry: (r + 0.5) / rows,
            alpha: rand(0.10, 0.28),
          })
        }
      }
    }
    skyline.push({ xFrac: x, wFrac: w, hPx, hasSpire, litWindows })
    x += w + rand(-0.006, 0.008)
  }
}

function buildStars(): void {
  const count = Math.min(72, Math.max(28, Math.floor((width * height) / 18000)))
  stars = Array.from({ length: count }, () => ({
    x: Math.random() * width,
    y: Math.random() * height * 0.72,
    r: rand(0.5, 1.35),
    phase: Math.random() * Math.PI * 2,
    speed: rand(0.5, 1.6),
  }))
}

function resizeCanvas(): void {
  if (!canvas) return
  dpr = Math.min(2, globalThis.devicePixelRatio || 1)
  width = globalThis.innerWidth || 1280
  height = globalThis.innerHeight || 720
  canvas.width = Math.max(1, Math.floor(width * dpr))
  canvas.height = Math.max(1, Math.floor(height * dpr))
  canvas.style.width = width + 'px'
  canvas.style.height = height + 'px'
  if (ctx) {
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0)
  }
  buildSkyline()
  buildStars()
}

function chooseStyle(): BurstStyle {
  const r = Math.random()
  if (r < 0.24) return 'peony'
  if (r < 0.48) return 'willow'
  if (r < 0.70) return 'chrysanthemum'
  if (r < 0.87) return 'double-ring'
  return 'palm'
}

function launchRocketTo(sx: number, sy: number, forcedStyle?: BurstStyle): void {
  if (!enabled || gameRunning || reducedMotion() || !canvas || width < 10 || height < 10) return
  if (rockets.length >= MAX_ROCKETS) rockets.shift()

  const clampedX = Math.max(width * 0.08, Math.min(width * 0.92, sx))
  const clampedY = Math.max(height * 0.11, Math.min(height * 0.62, sy))
  const z = rand(190, 520)
  const target = screenToWorld(clampedX, clampedY, z)
  const start = screenToWorld(clampedX + rand(-42, 42), height + 18, z + rand(-35, 35))
  const flightTime = rand(0.68, 1.05)

  const vx = (target.x - start.x) / flightTime
  const vz = (target.z - start.z) / flightTime
  const vy = (target.y - start.y - 0.5 * GRAVITY * 0.45 * flightTime * flightTime) / flightTime

  rockets.push({
    x: start.x,
    y: start.y,
    z: start.z,
    vx,
    vy,
    vz,
    targetY: target.y,
    style: forcedStyle ?? chooseStyle(),
    palette: pick(PALETTES),
    age: 0,
    maxAge: flightTime,
    trail: [],
    smokeTimer: 0,
  })
  ensureLoop()
}

function pushParticle(p: Particle): void {
  if (particles.length >= MAX_PARTICLES) {
    // Drop oldest non-secondary or oldest entry so bursts remain crisp.
    particles.shift()
  }
  particles.push(p)
}

function detonate(r: Rocket): void {
  const { x, y, z, style, palette } = r
  flashes.push({
    x,
    y,
    z,
    rgb: palette.mid,
    age: 0,
    life: style === 'willow' ? 0.55 : 0.38,
    radius: style === 'palm' ? 190 : 155,
  })

  const makeSphereDir = (): [number, number, number] => {
    const u = Math.random() * 2 - 1
    const theta = Math.random() * Math.PI * 2
    const rad = Math.sqrt(Math.max(0, 1 - u * u))
    return [rad * Math.cos(theta), u, rad * Math.sin(theta)]
  }

  if (style === 'peony') {
    const count = 78
    const speedBase = rand(180, 235)
    for (let i = 0; i < count; i++) {
      const [dx, dy, dz] = makeSphereDir()
      const spd = speedBase * rand(0.72, 1.08)
      pushParticle({
        x, y, z, prevX: x, prevY: y, prevZ: z,
        vx: dx * spd, vy: dy * spd, vz: dz * spd,
        age: 0, life: rand(1.15, 1.85), drag: 1.55, gravityScale: 0.42,
        size: rand(1.6, 2.5), color: palette, crackle: Math.random() < 0.14,
        isSecondary: false, trailLen: 0.35, flickerPhase: Math.random() * 6.28,
      })
    }
  } else if (style === 'willow') {
    const goldPalette = PALETTES[0]
    const count = 66
    const speedBase = rand(145, 195)
    for (let i = 0; i < count; i++) {
      const [dx, dy, dz] = makeSphereDir()
      const spd = speedBase * rand(0.65, 1.08)
      pushParticle({
        x, y, z, prevX: x, prevY: y, prevZ: z,
        vx: dx * spd, vy: dy * spd - 20, vz: dz * spd,
        age: 0, life: rand(2.1, 3.15), drag: 1.32, gravityScale: 0.56,
        size: rand(1.3, 2.0), color: Math.random() < 0.8 ? goldPalette : PALETTES[1],
        crackle: false, isSecondary: false, trailLen: 1.35, flickerPhase: Math.random() * 6.28,
      })
    }
  } else if (style === 'chrysanthemum') {
    const count = 92
    const speedBase = rand(215, 275)
    for (let i = 0; i < count; i++) {
      const [dx, dy, dz] = makeSphereDir()
      const spd = speedBase * rand(0.88, 1.04)
      pushParticle({
        x, y, z, prevX: x, prevY: y, prevZ: z,
        vx: dx * spd, vy: dy * spd, vz: dz * spd,
        age: 0, life: rand(1.35, 1.95), drag: 1.75, gravityScale: 0.34,
        size: rand(1.5, 2.3), color: palette, crackle: Math.random() < 0.22,
        isSecondary: false, trailLen: 1.05, flickerPhase: Math.random() * 6.28,
      })
    }
  } else if (style === 'double-ring') {
    const pitch = rand(-0.65, 0.65)
    const roll = rand(-0.65, 0.65)
    const cp = Math.cos(pitch), sp = Math.sin(pitch)
    const cr = Math.cos(roll), sr = Math.sin(roll)
    const innerPalette = palette === PALETTES[0] ? PALETTES[3] : PALETTES[0]
    for (const ring of [
      { count: 44, spd: rand(195, 235), pal: palette, size: 2.2 },
      { count: 28, spd: rand(105, 130), pal: innerPalette, size: 1.9 },
    ]) {
      for (let i = 0; i < ring.count; i++) {
        const a = (i / ring.count) * Math.PI * 2
        const rx = Math.cos(a) * ring.spd
        const ry = 0
        const rz = Math.sin(a) * ring.spd
        // Rotate 3D ring for true perspective tilt.
        const y1 = ry * cp - rz * sp
        const z1 = ry * sp + rz * cp
        const x2 = rx * cr - y1 * sr
        const y2 = rx * sr + y1 * cr
        pushParticle({
          x, y, z, prevX: x, prevY: y, prevZ: z,
          vx: x2, vy: y2, vz: z1,
          age: 0, life: rand(1.35, 1.9), drag: 1.5, gravityScale: 0.30,
          size: ring.size, color: ring.pal, crackle: false,
          isSecondary: false, trailLen: 0.65, flickerPhase: Math.random() * 6.28,
        })
      }
    }
  } else {
    // Palm: bold golden sweeping fronds + crisp warm core
    const frondCount = 12
    const pal = Math.random() < 0.75 ? PALETTES[0] : PALETTES[1]
    for (let f = 0; f < frondCount; f++) {
      const [dx, dy, dz] = makeSphereDir()
      const baseSpd = rand(185, 245)
      for (let s = 0; s < 5; s++) {
        const frac = 0.6 + s * 0.1
        pushParticle({
          x, y, z, prevX: x, prevY: y, prevZ: z,
          vx: dx * baseSpd * frac + rand(-10, 10),
          vy: dy * baseSpd * frac - 15,
          vz: dz * baseSpd * frac + rand(-10, 10),
          age: 0, life: rand(1.65, 2.35), drag: 1.48, gravityScale: 0.58,
          size: rand(1.9, 2.8), color: pal, crackle: s === 4 && Math.random() < 0.45,
          isSecondary: false, trailLen: 1.25, flickerPhase: Math.random() * 6.28,
        })
      }
    }
  }
}

function spawnCrackle(p: Particle): void {
  const count = 4
  for (let i = 0; i < count; i++) {
    const a = Math.random() * Math.PI * 2
    const e = rand(-0.6, 0.6)
    const spd = rand(42, 82)
    pushParticle({
      x: p.x, y: p.y, z: p.z,
      prevX: p.x, prevY: p.y, prevZ: p.z,
      vx: Math.cos(a) * spd, vy: e * spd, vz: Math.sin(a) * spd,
      age: 0, life: rand(0.22, 0.42), drag: 2.8, gravityScale: 0.45,
      size: rand(0.9, 1.4), color: PALETTES[0], crackle: false,
      isSecondary: true, trailLen: 0.25, flickerPhase: Math.random() * 6.28,
    })
  }
}

function shouldRun(): boolean {
  return enabled && !gameRunning && !reducedMotion() && !document.hidden && !!canvas
}

function stopLoop(): void {
  if (rafId !== null) {
    globalThis.cancelAnimationFrame?.(rafId)
    rafId = null
  }
}

function clearAmbient(): void {
  if (ambientTimer !== null) {
    globalThis.clearTimeout?.(ambientTimer)
    ambientTimer = null
  }
}

function scheduleAmbient(delayMs?: number): void {
  clearAmbient()
  if (!shouldRun()) return
  const wait = delayMs ?? rand(AMBIENT_MIN_MS, AMBIENT_MAX_MS)
  ambientTimer = globalThis.setTimeout(() => {
    ambientTimer = null
    if (!shouldRun()) return
    const x = rand(width * 0.14, width * 0.86)
    const y = rand(height * 0.15, height * 0.42)
    launchRocketTo(x, y)
    scheduleAmbient()
  }, wait)
}

function renderSkyAndSkyline(nowSec: number): void {
  if (!ctx) return
  ctx.clearRect(0, 0, width, height)

  // Twinkling high-altitude stars
  for (const s of stars) {
    const twinkle = 0.28 + 0.42 * (0.5 + 0.5 * Math.sin(nowSec * s.speed + s.phase))
    ctx.fillStyle = `rgba(244, 238, 224, ${twinkle.toFixed(3)})`
    ctx.beginPath()
    ctx.arc(s.x, s.y, s.r, 0, Math.PI * 2)
    ctx.fill()
  }

  // Subtle warm champagne horizon glow behind skyline
  const glow = ctx.createRadialGradient(width * 0.5, height * 1.03, 20, width * 0.5, height * 1.0, Math.max(width, height) * 0.56)
  glow.addColorStop(0, 'rgba(218, 178, 102, 0.11)')
  glow.addColorStop(0.45, 'rgba(92, 108, 146, 0.06)')
  glow.addColorStop(1, 'rgba(6, 9, 17, 0)')
  ctx.fillStyle = glow
  ctx.fillRect(0, height * 0.42, width, height * 0.58)

  // Minimalist distant architectural skyline silhouette
  ctx.fillStyle = 'rgba(7, 10, 18, 0.88)'
  for (const b of skyline) {
    const bx = b.xFrac * width
    const bw = b.wFrac * width
    const by = height - b.hPx
    ctx.fillRect(bx, by, bw + 1, b.hPx + 2)
    if (b.hasSpire) {
      ctx.fillRect(bx + bw * 0.48, by - 22, 1.5, 22)
    }
    for (const w of b.litWindows) {
      ctx.fillStyle = `rgba(240, 204, 134, ${w.alpha.toFixed(2)})`
      ctx.fillRect(bx + w.rx * bw, by + w.ry * b.hPx, 1.6, 2.2)
    }
    ctx.fillStyle = 'rgba(7, 10, 18, 0.88)'
  }
}

function stepAndRender(nowMs: number): void {
  rafId = null
  if (!shouldRun() || !ctx) return
  const dt = lastFrameMs > 0 ? Math.min(0.05, Math.max(0.001, (nowMs - lastFrameMs) / 1000)) : 1 / 60
  lastFrameMs = nowMs

  // Update flashes
  flashes = flashes.filter(f => {
    f.age += dt
    return f.age < f.life
  })

  // Update rockets
  const nextRockets: Rocket[] = []
  for (const r of rockets) {
    r.age += dt
    r.vy += GRAVITY * 0.45 * dt
    r.x += r.vx * dt
    r.y += r.vy * dt
    r.z += r.vz * dt
    r.trail.push({ x: r.x, y: r.y, z: r.z, alpha: 1 })
    if (r.trail.length > 14) r.trail.shift()
    for (const t of r.trail) t.alpha -= dt * 3.4

    r.smokeTimer += dt
    if (r.smokeTimer > 0.055 && smoke.length < MAX_SMOKE) {
      r.smokeTimer = 0
      smoke.push({
        x: r.x + rand(-4, 4),
        y: r.y + rand(-2, 4),
        z: r.z,
        vx: rand(-10, 10),
        vy: rand(-6, 8),
        age: 0,
        life: rand(0.9, 1.5),
        size: rand(5, 11),
      })
    }

    if (r.age >= r.maxAge || r.y <= r.targetY) {
      detonate(r)
    } else {
      nextRockets.push(r)
    }
  }
  rockets = nextRockets

  // Update smoke
  smoke = smoke.filter(s => {
    s.age += dt
    s.x += s.vx * dt
    s.y += s.vy * dt
    s.size += dt * 9
    return s.age < s.life
  })

  // Update particles
  const toCrackle: Particle[] = []
  particles = particles.filter(p => {
    p.age += dt
    if (p.age >= p.life) {
      if (p.crackle && !p.isSecondary) toCrackle.push(p)
      return false
    }
    p.prevX = p.x
    p.prevY = p.y
    p.prevZ = p.z
    const damping = Math.exp(-p.drag * dt)
    p.vx *= damping
    p.vy = p.vy * damping + GRAVITY * p.gravityScale * dt
    p.vz *= damping
    p.x += p.vx * dt
    p.y += p.vy * dt
    p.z += p.vz * dt
    return true
  })
  for (const cp of toCrackle) spawnCrackle(cp)

  // Draw base midnight sky + stars + skyline
  renderSkyAndSkyline(nowMs * 0.001)

  // Atmospheric detonation flashes
  ctx.save()
  ctx.globalCompositeOperation = 'lighter'
  for (const f of flashes) {
    const proj = project(f.x, f.y, f.z)
    if (!proj) continue
    const progress = f.age / f.life
    const alpha = Math.pow(1 - progress, 2) * 0.24
    const rad = f.radius * proj.scale * (0.7 + progress * 0.7)
    const g = ctx.createRadialGradient(proj.sx, proj.sy, 0, proj.sx, proj.sy, rad)
    g.addColorStop(0, `rgba(${f.rgb[0]}, ${f.rgb[1]}, ${f.rgb[2]}, ${alpha.toFixed(3)})`)
    g.addColorStop(1, 'rgba(0,0,0,0)')
    ctx.fillStyle = g
    ctx.beginPath()
    ctx.arc(proj.sx, proj.sy, rad, 0, Math.PI * 2)
    ctx.fill()
  }
  ctx.restore()

  // Subtle translucent smoke puffs from rockets
  for (const s of smoke) {
    const proj = project(s.x, s.y, s.z)
    if (!proj) continue
    const alpha = Math.sin((s.age / s.life) * Math.PI) * 0.055
    ctx.fillStyle = `rgba(210, 212, 224, ${alpha.toFixed(3)})`
    ctx.beginPath()
    ctx.arc(proj.sx, proj.sy, s.size * proj.scale, 0, Math.PI * 2)
    ctx.fill()
  }

  // Depth-sort 3D particles far -> near
  particles.sort((a, b) => b.z - a.z)

  // Draw rocket ascent trails & bright heads
  ctx.save()
  ctx.globalCompositeOperation = 'lighter'
  for (const r of rockets) {
    for (let i = 1; i < r.trail.length; i++) {
      const a = project(r.trail[i - 1].x, r.trail[i - 1].y, r.trail[i - 1].z)
      const b = project(r.trail[i].x, r.trail[i].y, r.trail[i].z)
      if (!a || !b) continue
      const alpha = Math.max(0, r.trail[i].alpha) * 0.65
      ctx.strokeStyle = `rgba(244, 212, 146, ${alpha.toFixed(3)})`
      ctx.lineWidth = Math.max(0.8, 1.8 * b.scale)
      ctx.beginPath()
      ctx.moveTo(a.sx, a.sy)
      ctx.lineTo(b.sx, b.sy)
      ctx.stroke()
    }
    const head = project(r.x, r.y, r.z)
    if (head) {
      ctx.fillStyle = 'rgba(255, 248, 228, 0.96)'
      ctx.beginPath()
      ctx.arc(head.sx, head.sy, Math.max(1.6, 2.5 * head.scale), 0, Math.PI * 2)
      ctx.fill()
    }
  }

  // Draw 3D firework particles with cooling shift & tapered trails
  for (const p of particles) {
    const curr = project(p.x, p.y, p.z)
    if (!curr) continue
    const progress = p.age / p.life
    const flicker = p.isSecondary || progress > 0.72
      ? 0.65 + 0.35 * Math.sin(nowMs * 0.032 + p.flickerPhase)
      : 1
    const alpha = Math.max(0, (1 - Math.pow(progress, 1.55)) * flicker)
    if (alpha <= 0.015) continue
    const [r, g, b] = coolingColor(p.color, progress)

    const tailX = p.x - (p.x - p.prevX) * (2.6 + p.trailLen * 3.8)
    const tailY = p.y - (p.y - p.prevY) * (2.6 + p.trailLen * 3.8)
    const tailZ = p.z - (p.z - p.prevZ) * (2.6 + p.trailLen * 3.8)
    const tail = project(tailX, tailY, tailZ)

    const radius = Math.max(0.75, p.size * curr.scale * (1 - progress * 0.4))
    if (tail) {
      ctx.strokeStyle = `rgba(${r}, ${g}, ${b}, ${(alpha * 0.72).toFixed(3)})`
      ctx.lineWidth = radius * 1.15
      ctx.lineCap = 'round'
      ctx.beginPath()
      ctx.moveTo(tail.sx, tail.sy)
      ctx.lineTo(curr.sx, curr.sy)
      ctx.stroke()
    }

    ctx.fillStyle = `rgba(${r}, ${g}, ${b}, ${alpha.toFixed(3)})`
    ctx.beginPath()
    ctx.arc(curr.sx, curr.sy, radius, 0, Math.PI * 2)
    ctx.fill()
  }
  ctx.restore()

  ensureLoop()
}

function ensureLoop(): void {
  if (rafId !== null || !shouldRun()) return
  rafId = globalThis.requestAnimationFrame?.(stepAndRender) ?? null
}

function syncToggleUi(): void {
  const btn = document.getElementById('silvester-toggle')
  if (!btn) return
  btn.setAttribute('aria-pressed', String(enabled))
  const label = enabled ? 'Silvester Fireworks: ON' : 'Silvester Fireworks: OFF'
  btn.setAttribute('title', label)
  btn.setAttribute('aria-label', label)
}

function syncDocumentState(): void {
  document.documentElement.dataset.silvester = enabled ? 'on' : 'off'
  document.documentElement.dataset.gameRunning = gameRunning ? '1' : '0'
  syncToggleUi()
}

function clearEntities(): void {
  rockets = []
  particles = []
  smoke = []
  flashes = []
  if (ctx) {
    if (shouldRun()) renderSkyAndSkyline(performance.now() * 0.001)
    else ctx.clearRect(0, 0, width, height)
  }
}

function onBackgroundClick(event: PointerEvent): void {
  if (!shouldRun() || event.button !== 0) return
  const target = event.target as HTMLElement | null
  if (!target) return
  // Only launch when clicking empty launcher backdrop/canvas — never interfere with controls.
  if (target.closest('button, a, input, select, textarea, label, [role="dialog"], [role="tab"], .panel, .card, .actionbar, .titlebar, .notice, .modal')) {
    return
  }
  launchRocketTo(event.clientX, event.clientY)
}

function onVisibilityChange(): void {
  if (document.hidden) {
    stopLoop()
    clearAmbient()
  } else if (shouldRun()) {
    lastFrameMs = 0
    ensureLoop()
    scheduleAmbient(1600)
  }
}

export function setSilvesterGameRunning(running: boolean): void {
  gameRunning = running
  syncDocumentState()
  if (running) {
    stopLoop()
    clearAmbient()
  } else if (shouldRun()) {
    lastFrameMs = 0
    ensureLoop()
    scheduleAmbient(2200)
  }
}

export function toggleSilvester(): void {
  enabled = !enabled
  savePreference(enabled)
  syncDocumentState()
  if (!enabled) {
    stopLoop()
    clearAmbient()
    clearEntities()
  } else if (shouldRun()) {
    resizeCanvas()
    lastFrameMs = 0
    ensureLoop()
    // Tasteful celebratory welcome burst on re-enable
    launchRocketTo(width * 0.5, height * 0.28, 'willow')
    scheduleAmbient()
  }
}

export function initSilvester(): void {
  enabled = readSavedPreference()
  syncDocumentState()

  if (!canvas) {
    canvas = document.createElement('canvas')
    canvas.className = 'silvester-canvas'
    canvas.setAttribute('aria-hidden', 'true')
    document.body.prepend(canvas)
    ctx = canvas.getContext('2d')
    resizeCanvas()
    window.addEventListener('resize', resizeCanvas)
    window.addEventListener('pointerdown', onBackgroundClick)
    document.addEventListener('visibilitychange', onVisibilityChange)
  }

  if (shouldRun()) {
    lastFrameMs = 0
    ensureLoop()
    scheduleAmbient(AMBIENT_FIRST_MS)
  }
}
