// Project the trefoil and engrave lines along the visible side of its tube.
const canvas = document.querySelector('#knot')
const context = canvas.getContext('2d')
const reduced = matchMedia('(prefers-reduced-motion: reduce)')
let yaw = 0, tilt = 0, targetYaw = 0, targetTilt = 0
let frame, previousTime
let pitch, unit, cols, rows, depth
const curve = Array.from({ length: 480 }, (_, step) => {
  const t = step * Math.PI / 240
  return [Math.sin(t) + 2 * Math.sin(2 * t), .44 + Math.cos(t) - 2 * Math.cos(2 * t), Math.sin(3 * t)]
})

function resize() {
  const width = canvas.clientWidth
  if (!width) return
  const height = canvas.clientHeight
  const scale = Math.min(Math.max(devicePixelRatio, 1), 2)
  canvas.width = width * scale
  canvas.height = height * scale
  context.scale(scale, scale)
  pitch = Math.max(.5, height / 240)
  unit = height / (7.5 * pitch)
  cols = Math.ceil(width / pitch)
  rows = Math.ceil(height / pitch)
  depth = new Float32Array(rows * cols)
  draw()
}

function draw() {
  if (!depth) return
  depth.fill(-Infinity)
  context.save()
  context.resetTransform()
  context.clearRect(0, 0, canvas.width, canvas.height)
  context.restore()
  const radius = unit * .58
  const ca = Math.cos(yaw), sa = Math.sin(yaw)
  const cb = Math.cos(tilt), sb = Math.sin(tilt)
  const points = []
  for (const [u, v, w] of curve) {
    const rotated = w * ca - u * sa
    const x = cols / 2 + unit * (u * ca + w * sa)
    const y = rows / 2 + unit * (v * cb + rotated * sb)
    const z = unit * (rotated * cb - v * sb)
    points.push({ x, y, z })
    for (let j = Math.ceil(y - radius); j <= y + radius; j++) {
      for (let i = Math.ceil(x - radius); i <= x + radius; i++) {
        const dx = (i - x) / radius
        const dy = (j - y) / radius
        const square = 1 - dx * dx - dy * dy
        if (square < 0) continue
        const dz = Math.sqrt(square)
        const index = j * cols + i
        const front = z + radius * dz
        if (front <= depth[index]) continue
        depth[index] = front
      }
    }
  }
  engrave(points, radius)
}

function engrave(points, radius) {
  const lines = Math.max(6, Math.min(15, Math.round(canvas.clientWidth / 31)))
  const strokes = Array.from({ length: 8 }, () => new Path2D())
  // The normal and binormal span the cross section perpendicular to the tangent.
  for (let i = 0; i < points.length; i++) {
    const p = points[i]
    const next = points[(i + 1) % points.length]
    const dx = next.x - p.x, dy = next.y - p.y, dz = next.z - p.z
    const planar = Math.hypot(dx, dy)
    const length = Math.hypot(planar, dz)
    p.nx = -dy / planar
    p.ny = dx / planar
    p.bx = -p.ny * dz / length
    p.by = p.nx * dz / length
    p.bz = planar / length
  }
  for (let line = 1 - lines; line < lines; line++) {
    const across = line / lines
    const front = Math.sqrt(1 - across * across)
    let lastX, lastY
    for (let i = 0; i <= points.length; i++) {
      const p = points[i % points.length]
      const u = across * p.nx + front * p.bx
      const v = across * p.ny + front * p.by
      const x = p.x + radius * u, y = p.y + radius * v
      const z = p.z + radius * front * p.bz
      // Interpolate between samples to keep the silhouette smooth at crossings.
      const left = Math.floor(x), top = Math.floor(y)
      const offset = top * cols + left
      const dx = x - left, dy = y - top
      const near = (1 - dy) * ((1 - dx) * depth[offset] + dx * depth[offset + 1])
        + dy * ((1 - dx) * depth[offset + cols] + dx * depth[offset + cols + 1])
      if (near > z + .6) {
        lastX = undefined
        continue
      }
      if (lastX !== undefined) {
        const weight = Math.round(3 + 1.8 * u + 2.4 * v - .6 * p.z / unit)
        const stroke = strokes[Math.min(7, Math.max(0, weight))]
        stroke.moveTo(lastX, lastY)
        stroke.lineTo(x * pitch, y * pitch)
      }
      lastX = x * pitch
      lastY = y * pitch
    }
  }
  context.lineCap = 'round'
  context.strokeStyle = getComputedStyle(canvas).color
  strokes.forEach((stroke, weight) => {
    context.lineWidth = Math.max(.45, radius * pitch / lines * (.25 + .115 * weight))
    context.stroke(stroke)
  })
}
function animate(time) {
  const blend = 1 - Math.exp(-(previousTime ? time - previousTime : 16) / 85)
  previousTime = time
  yaw += (targetYaw - yaw) * blend
  tilt += (targetTilt - tilt) * blend
  if (Math.abs(targetYaw - yaw) + Math.abs(targetTilt - tilt) < .001) {
    yaw = targetYaw
    tilt = targetTilt
    frame = previousTime = undefined
  } else frame = requestAnimationFrame(animate)
  draw()
}
function aim(x, y) {
  if (reduced.matches) return
  targetYaw = x
  targetTilt = y
  frame ??= requestAnimationFrame(animate)
}
function follow(event) {
  if (!event.isPrimary || (event.pointerType === 'touch' && !event.buttons)) return
  const rect = canvas.getBoundingClientRect()
  const offset = value => Math.max(-.5, Math.min(.5, value - .5))
  aim(offset((event.clientX - rect.left) / rect.width) * 1.45,
      offset((event.clientY - rect.top) / rect.height) * 1.3)
}
canvas.onpointerdown = follow
canvas.onpointermove = follow
canvas.onpointerleave = canvas.onpointercancel = () => aim(0, 0)
canvas.onpointerup = event => { if (event.pointerType !== 'mouse') aim(0, 0) }
reduced.onchange = () => {
  cancelAnimationFrame(frame)
  frame = previousTime = undefined
  yaw = tilt = targetYaw = targetTilt = 0
  draw()
}
new ResizeObserver(resize).observe(canvas)
window.addEventListener('themechange', draw)
