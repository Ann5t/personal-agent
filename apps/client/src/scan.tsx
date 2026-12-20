import { useEffect, useRef, useState } from 'react'
import { BackStep, Problem } from './primitives'
import { resample } from './invite-image'

// Only decoded invitation text leaves this component. Frames never leave the device.
export function Scanner({
  onCode,
  close,
}: {
  onCode: (raw: string) => boolean
  close: () => void
}) {
  const video = useRef<HTMLVideoElement>(null)
  const [error, report] = useState('')
  const [hint, tell] = useState('将二维码对准取景框')
  const callbacks = useRef({ onCode, close })
  callbacks.current = { onCode, close }
  useEffect(() => {
    let live = true,
      timer: number | undefined,
      stream: MediaStream | undefined
    const screen = video.current!
    const stop = () => {
      live = false
      clearTimeout(timer)
      stream?.getTracks().forEach((t) => t.stop())
      screen.srcObject = null
      window.PersonalAgent?.scanning?.(false)
    }
    const hide = () => {
      if (document.hidden) {
        stop()
        callbacks.current.close()
      }
    }
    const failed = () => {
      if (!live) return
      stop()
      report('无法使用相机。请允许相机权限，或返回后从图片识别、粘贴连接码。')
    }
    async function begin() {
      try {
        window.PersonalAgent?.scanning?.(true)
        stream = await navigator.mediaDevices.getUserMedia({
          video: {
            facingMode: { ideal: 'environment' },
            width: { ideal: 1280 },
            height: { ideal: 960 },
          },
          audio: false,
        })
        if (!live) {
          stream.getTracks().forEach((t) => t.stop())
          return
        }
        screen.srcObject = stream
        const [{ default: decode }] = await Promise.all([import('jsqr'), screen.play()])
        if (!live) return
        const canvas = document.createElement('canvas')
        const ctx = canvas.getContext('2d', { willReadFrequently: true })
        if (!ctx) {
          failed()
          return
        }
        let missed = 0
        const frame = () => {
          if (!live) return
          try {
            const w = screen.videoWidth,
              h = screen.videoHeight,
              edge = Math.min(w, h)
            if (edge && screen.readyState >= 2) {
              const n = Math.min(900, edge)
              if (canvas.width !== n) canvas.width = canvas.height = n
              ctx.drawImage(screen, (w - edge) / 2, (h - edge) / 2, edge, edge, 0, 0, n, n)
              const pixels = ctx.getImageData(0, 0, n, n)
              const read = (image: ImageData) =>
                decode(image.data, image.width, image.height, { inversionAttempts: 'dontInvert' })
              let answer = read(pixels)
              // Dense codes shown on another screen can alias at a fixed distance.
              // Keep perspective detection first. Limit the flat-grid retry on slower phones.
              if (!answer && missed % 3 === 1) {
                const grid = resample(pixels, 'bounds')
                if (grid) answer = read(grid)
              }
              if (answer) {
                if (callbacks.current.onCode(answer.data)) {
                  stop()
                  return
                }
                tell('请扫描个人助手提供的二维码')
                missed = 0
              } else if (++missed === 10) tell('让二维码完整放进框内，四周留出白边。')
            }
            timer = window.setTimeout(frame, 210)
          } catch {
            failed()
          }
        }
        stream.getVideoTracks()[0]?.addEventListener('ended', failed, { once: true })
        frame()
      } catch {
        failed()
      }
    }
    document.addEventListener('visibilitychange', hide)
    void begin()
    return () => {
      document.removeEventListener('visibilitychange', hide)
      stop()
    }
  }, [])
  return (
    <>
      <BackStep onBack={close} />
      {!error && (
        <>
          <div className="scanner">
            <video ref={video} muted autoPlay playsInline />
          </div>
          <p role="status">{hint}</p>
        </>
      )}
      <Problem text={error} />
      <button className="quiet" onClick={close}>
        {error ? '返回连接页' : '取消扫描'}
      </button>
    </>
  )
}
