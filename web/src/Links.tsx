import { useEffect, useRef, useState } from 'react'
import { HandPixelated } from 'runeicons-react/icons/HandPixelated'

function fragments(image: HTMLImageElement, canvas: HTMLCanvasElement) {
  const ctx = canvas.getContext('2d')
  const sample = document.createElement('canvas')
  const brush = sample.getContext('2d')
  if (!ctx || !brush) return
  const cells = 112
  sample.width = sample.height = cells
  brush.drawImage(image, 0, 0, cells, cells)
  const pixels = brush.getImageData(0, 0, cells, cells).data
  let seed = 4017
  function random() {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0
    return seed / 4294967296
  }
  const parts: {
    x: number
    y: number
    scatter: boolean
    size: number
    sx: number
    sy: number
    tx: number
    ty: number
    tone: string
    shade: number
    glyph: string
    phase: number
    speed: number
  }[] = []
  for (let y = 0; y < cells; y++)
    for (let x = 0; x < cells; x++) {
      const i = (y * cells + x) * 4
      if (pixels[i + 3] < 95) continue
      const u = x / cells,
        v = y / cells
      const violet = pixels[i + 2] - pixels[i] > 28
      const edge = Math.abs((u - 0.5) * 0.66 - (v - 0.5) * 0.75)
      const cross = (u - 0.5) * 0.75 + (v - 0.5) * 0.66
      const torn = Math.max(0, 0.24 - Math.abs(u - 0.49 + 0.48 * (v - 0.5) + Math.sin(v * 26) * 0.02))
      const erosion = Math.max(torn * 2, (edge - 0.31) * 4, (Math.abs(cross) - 0.16) * 4)
      const scatter = random() < erosion * 0.67
      const sign = cross < 0 ? -1 : 1
      const angle = random() * Math.PI * 2
      const radius = 0.09 + random() * 0.31
      const dist = scatter ? 0.012 + Math.pow(random(), 2.5) * 0.196 : 0
      parts.push({
        x: u,
        y: v,
        scatter,
        size: 0.23 + random() * 0.86,
        sx: sign * dist * (0.49 + random() * 0.64),
        sy: dist * (random() * 1.65 - 0.86),
        tx: Math.cos(angle) * radius + (u - 0.5) * 0.41,
        ty: Math.sin(angle) * radius + (v - 0.5) * 0.46,
        tone: violet ? '#5630fa' : '#141318',
        shade: pixels[i],
        glyph: random() < 0.17 ? '01+×='.charAt(Math.floor(random() * 5)) : '',
        phase: random() * Math.PI * 2,
        speed: random() * 0.9 + 0.5,
      })
    }
  // The two lines preview the edit used in the paper's worked example.
  const targetWidth = 150
  sample.width = sample.height = targetWidth
  brush.textAlign = 'center'
  brush.textBaseline = 'middle'
  brush.font = 'bold 32px Arial, sans-serif'
  brush.fillText('3 × 2 = 6', 75, 56, 118)
  brush.fillText('7 × 2 = 14', 75, 94, 123)
  const mask = brush.getImageData(0, 0, targetWidth, targetWidth).data
  const targets: { x: number; y: number }[] = []
  for (let i = 0; i < mask.length; i += 4) {
    if (mask[i + 3] < 110) continue
    const x = ((i / 4) % targetWidth) / targetWidth
    const y = Math.floor(i / 4 / targetWidth) / targetWidth
    targets.push({ x, y })
  }
  const n = Math.min(1500, Math.round(canvas.clientWidth * Math.min(2, Math.max(1.4, devicePixelRatio))))
  canvas.width = canvas.height = n
  const scale = n / 1.4,
    pad = (n - scale) / 2,
    cell = scale / cells
  ctx.font = '600 ' + Math.round(cell * 1.48) + 'px monospace'
  ctx.textBaseline = 'top'
  // The original texture stays sharp between the missing tiles.
  const base = document.createElement('canvas')
  base.width = base.height = n
  const art = base.getContext('2d')!
  art.drawImage(image, pad, pad, scale, scale)
  for (const f of parts)
    if (f.scatter) art.clearRect(pad + f.x * scale, pad + f.y * scale, cell + 0.4, cell + 0.4)
  return (time: number, amount: number, mouseX: number, mouseY: number, hover: number) => {
    ctx.globalAlpha = 1
    ctx.clearRect(0, 0, n, n)
    if (amount < 0.008) ctx.drawImage(base, 0, 0)
    const active = []
    const convergence = Math.max(0, (amount - 0.57) / 0.43)
    const settle = convergence * convergence * (3 - 2 * convergence)
    let index = 0
    for (const p of parts) {
      const target = targets[index++]
      const dx = p.x - mouseX,
        dy = p.y - mouseY
      const pull = hover * Math.max(0, 1 - (dx * dx + dy * dy) * 68)
      const delta = Math.max(amount, pull * 0.56)
      if (!p.scatter && delta < 0.008) continue
      const x = pad + p.x * scale,
        y = pad + p.y * scale
      if (!p.scatter && amount < 0.008) ctx.clearRect(x - 0.2, y - 0.2, cell + 0.65, cell + 0.65)
      const wind = Math.sin(p.phase + time * p.speed) * (0.003 + amount * 0.02)
      const xx = x + scale * (p.sx + (p.tx * amount + dx * pull * 0.91) + wind)
      const yy = y + scale * (p.sy + (p.ty * amount + dy * pull * 0.91) + wind * 0.8)
      active.push({ xx, yy, p, delta, target })
    }
    for (const { xx, yy, p, delta, target } of active) {
      const alpha = Math.min(1, 0.42 + 0.65 * (1 - p.shade / 255) + delta * 0.2)
      const side = cell * p.size * (p.scatter ? 0.94 : 1.45 - delta * 0.6)
      if (target && settle > 0) {
        const x = xx + (pad + target.x * scale - xx) * settle
        const y = yy + (pad + target.y * scale - yy) * settle
        const size = side + ((scale / targetWidth) * 0.94 - side) * settle
        ctx.fillStyle = settle < 0.4 ? p.tone : target.y < 0.5 ? '#151517' : '#5534f5'
        ctx.globalAlpha = alpha + (1 - alpha) * settle
        ctx.fillRect(x, y, size, size)
        continue
      }
      const clear = Math.max(
        0,
        1 - Math.max(0, Math.abs((yy - n / 2) / scale) - 0.24, Math.abs((xx - n / 2) / scale) - 0.45) * 5,
      )
      ctx.fillStyle = p.tone
      ctx.globalAlpha = alpha * (1 - settle * (0.6 + clear * 0.4))
      if (p.glyph) ctx.fillText(p.glyph, xx, yy)
      else ctx.fillRect(Math.round(xx), Math.round(yy), side, side)
    }
  }
}

export function Links() {
  const sheet = useRef<HTMLCanvasElement>(null)
  const still = useRef<HTMLImageElement>(null)
  const button = useRef<HTMLButtonElement>(null)
  const [pressed, setPressed] = useState(false)
  const [tapped, setTapped] = useState(false)
  useEffect(() => {
    const canvas = sheet.current!,
      image = still.current!,
      control = button.current!
    const abort = new AbortController()
    const options = { signal: abort.signal }
    const media = matchMedia('(prefers-reduced-motion: reduce)')
    let draw: ReturnType<typeof fragments>,
      frame = 0,
      previous = 0,
      clock = 0,
      amount = 0,
      visible = false
    let inside = false,
      hover = 0,
      held = false,
      x = 0.5,
      y = 0.5,
      timeout = 0,
      start = 0
    function paint(now: number) {
      frame = 0
      if (!draw || !visible || document.hidden) return
      const dt = previous ? Math.min(0.04, (now - previous) / 1000) : 0
      previous = now
      const reduce = media.matches
      clock += reduce ? 0 : dt
      amount += (Number(held) - amount) * (reduce ? 1 : 1 - Math.exp(-dt * 6.7))
      hover = reduce ? 0 : hover + (Number(inside) - hover) * (1 - Math.exp(-dt * 15))
      if (Math.abs(Number(held) - amount) < 0.005) amount = Number(held)
      draw(clock, amount, x, y, hover)
      image.style.visibility = 'hidden'
      canvas.style.visibility = 'visible'
      if (!reduce && (inside || hover > 0.01 || amount !== 0 || clock < 4.5))
        frame = requestAnimationFrame(paint)
      else previous = 0
    }
    function wake() {
      if (!frame) frame = requestAnimationFrame(paint)
    }
    function press() {
      clearTimeout(timeout)
      setTapped(false)
      held = true
      setPressed(true)
      start = performance.now()
      wake()
    }
    function release() {
      held = false
      setPressed(false)
      clearTimeout(timeout)
      wake()
    }
    function tap() {
      setTapped(true)
      timeout = window.setTimeout(release, 1650)
    }
    function cancel() {
      inside = false
      release()
    }
    control.addEventListener(
      'pointermove',
      (e) => {
        const rect = control.getBoundingClientRect()
        x = (e.clientX - rect.left) / rect.width
        y = (e.clientY - rect.top) / rect.width
        inside = e.pointerType !== 'touch' && x >= 0 && x <= 1 && y >= 0 && y <= 1
        wake()
      },
      options,
    )
    control.addEventListener(
      'pointerleave',
      () => {
        inside = false
        wake()
      },
      options,
    )
    control.addEventListener(
      'pointerdown',
      (e) => {
        if (!e.isPrimary || e.button !== 0) return
        control.setPointerCapture(e.pointerId)
        press()
      },
      options,
    )
    control.addEventListener(
      'pointerup',
      (e) => {
        if (!e.isPrimary || !held) return
        if (performance.now() - start < 170) tap()
        else release()
      },
      options,
    )
    control.addEventListener('pointercancel', cancel, options)
    control.addEventListener(
      'lostpointercapture',
      (e) => {
        if (e.buttons) cancel()
      },
      options,
    )
    control.addEventListener(
      'click',
      (e) => {
        if (e.detail === 0 && !held) {
          press()
          tap()
        }
      },
      options,
    )
    control.addEventListener('blur', cancel, options)
    window.addEventListener('blur', cancel, options)
    function build() {
      if (!image.naturalWidth || !canvas.clientWidth) return
      draw = fragments(image, canvas)
      wake()
    }
    const resize = new ResizeObserver(build)
    const viewport = new IntersectionObserver(([entry]) => {
      visible = entry.isIntersecting
      if (!visible) {
        cancel()
        previous = 0
      } else wake()
    })
    viewport.observe(control)
    resize.observe(canvas)
    image.addEventListener('load', build, options)
    media.addEventListener('change', wake, options)
    document.addEventListener(
      'visibilitychange',
      () => {
        if (document.hidden) cancel()
        previous = 0
        wake()
      },
      options,
    )
    return () => {
      abort.abort()
      resize.disconnect()
      viewport.disconnect()
      cancelAnimationFrame(frame)
      clearTimeout(timeout)
    }
  }, [])
  return (
    <button
      className="links"
      ref={button}
      aria-label="Scatter the links to reveal 3 times 2 is 6, then 7 times 2 is 14"
      aria-pressed={pressed}
    >
      <img ref={still} src="./links.webp" alt="" width="1700" height="1700" draggable="false" />
      <canvas aria-hidden="true" ref={sheet} />
      <span>
        <HandPixelated size={22} />
        {!pressed ? 'Hold to reveal' : tapped ? 'Double the estimate' : 'Release to reconnect'}
      </span>
    </button>
  )
}
