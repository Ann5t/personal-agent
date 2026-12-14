import { useState, useEffect, useRef } from 'react'
import { type Doc, bytes } from './schema'
import { useSession } from './workspace'
import { playable, original, api } from './api'
import { Busy, useAction, Problem } from './primitives'
import './media.css'

export function Media({ doc, second }: { doc: Doc; second?: number }) {
  const { space, appendShared, close, notice } = useSession()
  const active = space?.id === doc.space && !space.archived
  const { busy, error, run } = useAction()
  const node = useRef<HTMLMediaElement | null>(null)
  const [support, status] = useState<{ enabled: boolean; speech: boolean }>()
  const [text, result] = useState<{ start: number; text: string }>()
  const inspect = <T,>(input: object, signal?: AbortSignal) =>
    api<T>({ op: 'inspect', id: doc.id, version: doc.version, input }, signal)
  useEffect(() => {
    const ctl = new AbortController()
    void inspect<{ enabled: boolean; speech: boolean }>({ mode: 'media_status' }, ctl.signal)
      .then(status)
      .catch(() => {})
    return () => ctl.abort()
  }, [doc.id, doc.version])
  const quote = async (files: File[], caption: string) => {
    if (!active) return
    await appendShared(doc.space, caption, files)
    close()
    notice('已加入草稿')
  }
  const capture = () =>
    run(async () => {
      const video = node.current
      if (!(video instanceof HTMLVideoElement) || video.readyState < 2)
        throw new Error('请先播放到要引用的画面。')
      video.pause()
      const image = document.createElement('canvas')
      const scale = Math.min(1, 2048 / Math.max(video.videoWidth, video.videoHeight))
      image.width = Math.ceil(video.videoWidth * scale)
      image.height = Math.ceil(video.videoHeight * scale)
      const g = image.getContext('2d')
      if (!g) throw new Error('当前设备无法保存画面。')
      g.drawImage(video, 0, 0, image.width, image.height)
      const n = video.currentTime.toFixed(1)
      const blob = await new Promise<Blob | null>((done) => image.toBlob(done, 'image/jpeg', 0.93))
      if (!blob) throw new Error('未能读取该帧画面。')
      const file = new File(
        [blob],
        Array.from(doc.name).slice(0, 45).join('') + '-' + n + '秒.jpg',
        { type: 'image/jpeg' },
      )
      await quote([file], '')
    })
  const [src, show] = useState('')
  const [problem, set] = useState('')
  useEffect(() => {
    let visible = true
    let release: (() => void) | undefined
    void playable(doc)
      .then((player) => {
        if (!visible) {
          player.release()
          return
        }
        release = player.release
        show(player.src)
      })
      .catch(() => {
        if (visible) set('无法读取媒体文件，请检查设备连接。')
      })
    return () => {
      visible = false
      release?.()
    }
  }, [doc.id, doc.version])
  if (problem) return <p className="hint">{problem} 可下载原件后用其他应用打开。</p>
  if (!src) return <Busy />
  const props = {
    src,
    controls: true,
    onLoadedMetadata: (event: { currentTarget: HTMLMediaElement }) => {
      node.current = event.currentTarget
      if (second !== undefined && second < event.currentTarget.duration)
        event.currentTarget.currentTime = second
    },
    preload: 'metadata',
    'aria-label': doc.name,
    controlsList: 'nodownload noremoteplayback',
    disableRemotePlayback: true,
    onError: () => set('当前设备无法播放此格式或连接已中断。'),
  }
  const video = doc.mime.startsWith('video/')
  return (
    <>
      {video ? (
        <video className="media-player" playsInline {...props} />
      ) : (
        <audio className="media-player" {...props} />
      )}
      <div className="media-options">
        {video && active && (
          <button className="quiet" disabled={busy} onClick={capture}>
            引用当前画面
          </button>
        )}
        {support?.speech && (
          <button
            className="quiet"
            disabled={busy}
            onClick={() =>
              run(async () => {
                const start = Math.floor(node.current?.currentTime || 0)
                const text = await inspect<string>({ mode: 'transcribe', second: start })
                result({ start, text })
              })
            }
          >
            转写接下来 30 秒
          </button>
        )}
      </div>
      {support && !support.speech && (
        <details>
          <summary>助手能读取什么</summary>
          <p className="hint">
            {video && support.enabled
              ? '可用支持图片的模型按时间查看画面，也能读取内嵌文字字幕。'
              : ''}
            {!support.enabled ? '主设备尚未安装 FFmpeg，可在这里播放原件。' : ' '}
            主设备未启用本地语音转写。
          </p>
        </details>
      )}
      {busy && <Busy />}
      <Problem text={error} />
      {text && (
        <section>
          <span className="hint">从第 {text.start} 秒开始 · 本机自动转写</span>
          <p>{text.text}</p>
          {active && (
            <button
              className="quiet"
              onClick={() =>
                run(() =>
                  quote(
                    [],
                    '《' + doc.name + '》第 ' + text.start + ' 秒（自动转写）\n' + text.text,
                  ),
                )
              }
            >
              引用转写
            </button>
          )}
        </section>
      )}
    </>
  )
}
const step = 512
function hex(data: Uint8Array, at: number) {
  const width = Math.max(4, (at + data.length).toString(16).length)
  const lines = []
  for (let i = 0; i < data.length; i += 8) {
    const r = Array.from(data.subarray(i, i + 8))
    const hex = r.map((v) => v.toString(16).padStart(2, '0')).join(' ')
    const plain = r.map((v) => (v >= 32 && v <= 126 ? String.fromCharCode(v) : '·')).join('')
    lines.push((i + at).toString(16).padStart(width, '0') + '  ' + hex.padEnd(23) + '  ' + plain)
  }
  return lines.join('\n')
}
export function RawFile({ doc }: { doc: Doc }) {
  const [at, page] = useState<number>()
  const [data, set] = useState('')
  const [entry, edit] = useState('0')
  useEffect(() => {
    if (at === undefined) return
    const stop = new AbortController()
    set('')
    edit(String(at))
    original(doc, [at, Math.min(at + step, doc.size)], stop.signal)
      .then((r) => r.arrayBuffer())
      .then((raw) => {
        if (!stop.signal.aborted) set(hex(new Uint8Array(raw), at))
      })
      .catch(() => {
        if (!stop.signal.aborted) set('读取失败，请检查连接。')
      })
    return () => stop.abort()
  }, [at, doc.id, doc.version, doc.size])
  return (
    <>
      <p className="hint">已保存原件。可下载后用本机应用打开。</p>
      <details onToggle={(e) => page(e.currentTarget.open ? 0 : undefined)}>
        <summary>查看原始字节</summary>
        {at !== undefined && (
          <>
            <form
              className="hex-go"
              onSubmit={(e) => {
                e.preventDefault()
                page(Number(entry))
              }}
            >
              <input
                type="number"
                aria-label="起始字节"
                inputMode="numeric"
                min={0}
                max={doc.size - 1}
                required
                value={entry}
                onChange={(e) => edit(e.target.value)}
              />
              <button className="quiet">跳转</button>
            </form>
            <div className="hex-go">
              <button className="quiet" disabled={!at} onClick={() => page(Math.max(at - step, 0))}>
                上一段
              </button>
              <span className="hint">
                {bytes(Math.min(at + step, doc.size))} / {bytes(doc.size)}
              </span>
              <button
                className="quiet"
                disabled={at + step >= doc.size}
                onClick={() => page(at + step)}
              >
                下一段
              </button>
            </div>
            {data ? (
              <pre className="hex-raw" dir="ltr">
                {data}
              </pre>
            ) : (
              <Busy />
            )}
          </>
        )}
      </details>
    </>
  )
}
