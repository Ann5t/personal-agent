// Small, dense invitations can lose alternating modules when a screenshot is
// resized. For flat screenshots only, detect the three finder patterns and
// sample the centre of each cell. The QR library still decodes and checks all
// data. Photos take the normal perspective-aware path first.
export function resample(source: ImageData, mode: 'bounds' | 'full' | 'inset') {
  const { width, height, data } = source
  if (mode !== 'bounds' && (width > 760 || Math.abs(width - height) > 2)) return
  const xs = new Uint16Array(width),
    ys = new Uint16Array(height)
  const dark = (x: number, y: number) => data[(y * width + x) * 4 + 1] < 120
  for (let y = 0; y < height; y++)
    for (let x = 0; x < width; x++) {
      if (dark(x, y)) {
        xs[x]++
        ys[y]++
      }
    }
  function edges(hist: Uint16Array, min: number) {
    let a = 0,
      b = hist.length - 1
    while (a < b && hist[a] < min) a++
    while (b > a && hist[b] < min) b--
    return [a, b - a + 1]
  }
  const [left, w] = edges(xs, height / 10),
    [top, h] = edges(ys, width / 10)
  if (Math.min(w, h) < 90 || Math.abs(w - h) > Math.min(w, h) * 0.035) return
  // A full invitation has a four-cell white margin on each side. Use it
  // as a second measurement when resizing shifts the first dark pixel.
  const test = (x: number, y: number, n: number) => {
    if (mode === 'bounds')
      return dark(left + Math.floor(((x + 0.5) * w) / n), top + Math.floor(((y + 0.5) * h) / n))
    // Rasterized SVG cells can have unequal integer widths. Interpolate
    // at each actual centre, allowing for a one-pixel fit inside the frame.
    function centre(module: number, size: number) {
      const unit = size / (n + 8)
      const middle = (Math.round((module + 4) * unit) + Math.round((module + 5) * unit)) / 2
      return middle - 0.5 + (mode === 'inset' ? 0.5 - middle / size : 0)
    }
    const fx = centre(x, width)
    const fy = centre(y, height)
    const i = Math.floor(fx),
      j = Math.floor(fy)
    const a = fx - i,
      b = fy - j
    const row = (y: number) => {
      const k = (y * width + i) * 4 + 1
      return data[k] * (1 - a) + data[k + 4] * a
    }
    return row(j) * (1 - b) + row(j + 1) * b < 144
  }
  let best = 20,
    dim = 0
  for (let n = 21; n <= 177 && n <= Math.min(w, h); n += 4) {
    let errors = 0
    for (let x = 0; x < 7; x++)
      for (let y = 0; y < 7; y++) {
        // 7x7 finder: solid black border, one white ring, solid 3x3 centre.
        const black = Math.max(Math.abs(x - 3), Math.abs(y - 3)) !== 2
        for (const [dx, dy] of [
          [0, 0],
          [n - 7, 0],
          [0, n - 7],
        ]) {
          if (test(x + dx, y + dy, n) !== black) errors++
        }
      }
    // Timing strips distinguish otherwise similar grid sizes.
    for (let i = 8; i < n - 8; i++) if (test(i, 6, n) !== (i % 2 === 0)) errors++
    if (errors < best) {
      best = errors
      dim = n
    }
  }
  if (!dim) return
  const edge = (dim + 8) * 5
  const pixels = new Uint8ClampedArray(edge * edge * 4).fill(255)
  for (let y = 0; y < dim; y++)
    for (let x = 0; x < dim; x++) {
      if (!test(x, y, dim)) continue
      for (let dy = 0; dy < 5; dy++)
        for (let dx = 0; dx < 5; dx++) {
          const at = ((20 + 5 * y + dy) * edge + 20 + 5 * x + dx) * 4
          pixels[at] = pixels[at + 1] = pixels[at + 2] = 0
        }
    }
  return new ImageData(pixels, edge, edge)
}

export async function readImage(file: File) {
  if (file.size > 20 * 1024 * 1024) throw new Error('请选择较小的二维码图片。')
  let image: ImageBitmap
  try {
    image = await createImageBitmap(file)
  } catch {
    // Android photo pickers may hand WebView a reference before the image
    // is ready. Retry once from a snapshot of the same selected file.
    try {
      await new Promise((resolve) => window.setTimeout(resolve, 200))
      const copy = new Blob([await file.arrayBuffer()], { type: file.type })
      image = await createImageBitmap(copy)
    } catch {
      throw new Error('无法读取图片。请重新选择或粘贴连接码。')
    }
  }
  try {
    const canvas = document.createElement('canvas')
    const pen = canvas.getContext('2d', { willReadFrequently: true })
    if (!pen) throw new Error('无法读取图片。请粘贴电脑上的邀请。')
    const { default: jsQR } = await import('jsqr')
    const decode = (frame: ImageData) => {
      const raw = jsQR(frame.data, frame.width, frame.height, {
        inversionAttempts: 'dontInvert',
      })?.data
      return raw && raw.length <= 2048 && raw.startsWith('PA1|') ? raw : null
    }
    const edge = Math.max(image.width, image.height)
    for (const scale of [Math.min(1, 1800 / edge), Math.min(2, 880 / edge)]) {
      canvas.width = Math.max(1, Math.round(image.width * scale))
      canvas.height = Math.max(1, Math.round(image.height * scale))
      pen.fillStyle = 'white'
      pen.fillRect(0, 0, canvas.width, canvas.height)
      pen.drawImage(image, 0, 0, canvas.width, canvas.height)
      const frame = pen.getImageData(0, 0, canvas.width, canvas.height)
      const direct = decode(frame)
      if (direct) return direct
      for (const mode of ['bounds', 'full', 'inset'] as const) {
        const corrected = resample(frame, mode)
        const code = corrected && decode(corrected)
        if (code) return code
      }
    }
    throw new Error('未识别到邀请。请让二维码充满画面并保留白边，或粘贴邀请。')
  } finally {
    image.close()
  }
}
