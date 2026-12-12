import { useRef, useState } from 'react'
import { Camera, Copy, Image as ImageIcon } from 'lucide-react'
import { QRCodeSVG } from 'qrcode.react'
import { Problem, useAction } from './primitives'

export function Invitation({ code, expires }: { code: string; expires: number }) {
  const [copied, set] = useState(false)
  const [manual, show] = useState(false)
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(code)
      set(true)
    } catch {
      show(true)
    }
  }
  return (
    <>
      <div className="qr">
        <QRCodeSVG
          value={code}
          marginSize={4}
          size={300}
          level="M"
          title="设备配对邀请"
          bgColor="#ffffff"
          fgColor="#102120"
        />
      </div>
      <p className="hint">
        请用手机里的个人助手扫码。邀请在{' '}
        {new Date(expires).toLocaleTimeString('zh-CN', {
          hour: '2-digit',
          minute: '2-digit',
          second: '2-digit',
        })}{' '}
        失效，只能使用一次。
      </p>
      <button className="subtle" onClick={copy}>
        <Copy />
        {copied ? '已复制邀请' : '复制邀请'}
      </button>
      {manual && (
        <label>
          请手动复制
          <textarea
            readOnly
            aria-label="一次性邀请"
            value={code}
            onFocus={(e) => e.currentTarget.select()}
          />
        </label>
      )}
    </>
  )
}

async function readImage(file: File) {
  if (file.size > 20 * 1024 * 1024) throw new Error('请选择较小的二维码图片。')
  const image = await createImageBitmap(file)
  try {
    const scale = Math.min(1, 1800 / Math.max(image.width, image.height))
    const canvas = document.createElement('canvas')
    canvas.width = Math.floor(image.width * scale)
    canvas.height = Math.floor(image.height * scale)
    const pen = canvas.getContext('2d', { willReadFrequently: true })
    if (!pen) throw new Error('无法读取图片。请粘贴电脑上的邀请。')
    pen.drawImage(image, 0, 0, canvas.width, canvas.height)
    const { default: jsQR } = await import('jsqr')
    const qr = jsQR(
      pen.getImageData(0, 0, canvas.width, canvas.height).data,
      canvas.width,
      canvas.height,
      { inversionAttempts: 'dontInvert' },
    )
    if (!qr?.data.startsWith('PA1|'))
      throw new Error('未识别到邀请。请让二维码充满画面并保留白边，或粘贴邀请。')
    return qr.data
  } finally {
    image.close()
  }
}
export function Join({
  name,
  editName,
  join,
  pending,
  android,
}: {
  name: string
  editName: (s: string) => void
  join: (code: string) => void
  pending: boolean
  android: boolean
}) {
  const { run, busy, error } = useAction()
  const camera = useRef<HTMLInputElement>(null)
  const picker = useRef<HTMLInputElement>(null)
  const [paste, show] = useState(false)
  const [code, fill] = useState('')
  function read(el: HTMLInputElement) {
    const file = el.files?.[0]
    if (!file) return
    el.value = ''
    void run(async () => join(await readImage(file)))
  }
  return (
    <>
      <p>在电脑的设置里打开“我的设备”，点“添加设备”。两台设备需要在同一网络或专网。</p>
      <label>
        本机名称
        <input maxLength={40} value={name} onChange={(e) => editName(e.target.value)} />
      </label>
      <input
        hidden
        type="file"
        ref={camera}
        accept="image/*"
        capture="environment"
        onChange={(e) => read(e.target)}
      />
      <input hidden type="file" ref={picker} accept="image/*" onChange={(e) => read(e.target)} />
      {paste || !android ? (
        <>
          <label>
            粘贴邀请
            <textarea
              rows={2}
              placeholder="粘贴电脑上复制的邀请"
              maxLength={2048}
              autoComplete="off"
              spellCheck={false}
              value={code}
              onChange={(e) => fill(e.target.value)}
            />
          </label>
          <button
            className="primary"
            disabled={!name.trim() || !code.trim() || busy || pending}
            onClick={() => join(code.trim())}
          >
            申请连接
          </button>
        </>
      ) : null}
      {android && (
        <button
          className={paste ? 'quiet' : 'primary'}
          disabled={pending || busy || !name.trim()}
          onClick={() => camera.current?.click()}
        >
          <Camera />
          拍摄二维码
        </button>
      )}
      <div className="join-options">
        <button
          className="quiet"
          disabled={busy || pending || !name.trim()}
          onClick={() => picker.current?.click()}
        >
          <ImageIcon />
          {busy ? '正在识别…' : '从图片识别'}
        </button>
        {android && !paste && (
          <button className="quiet" onClick={() => show(true)}>
            粘贴邀请
          </button>
        )}
      </div>
      <Problem text={error} />
    </>
  )
}
