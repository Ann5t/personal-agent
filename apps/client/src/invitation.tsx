import { readImage } from './invite-image'
import { Scanner } from './scan'
import { useRef, useState } from 'react'
import { Camera, Copy, Image as ImageIcon } from 'lucide-react'
import { QRCodeSVG } from 'qrcode.react'
import { Busy, Problem, useAction } from './primitives'

export function Invitation({
  code,
  expires,
  quick = false,
}: {
  code: string
  expires: number
  quick?: boolean
}) {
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
          size={315}
          ref={(el) => {
            if (!el) return
            // Use integer pixels per module on a regular desktop display.
            el.style.width = 3 * el.viewBox.baseVal.width + 'px'
          }}
          level="M"
          title="设备配对邀请"
          bgColor="#ffffff"
          fgColor="#102120"
        />
      </div>
      <p className="hint">
        {quick ? '可直接加入，请只交给自己的设备。连接码在 ' : '请用手机里的个人助手扫码。邀请在 '}
        {new Date(expires).toLocaleTimeString('zh-CN', {
          hour: '2-digit',
          minute: '2-digit',
          second: '2-digit',
        })}{' '}
        失效，只能使用一次。
      </p>
      <button className="subtle" onClick={copy}>
        <Copy />
        {copied ? '已复制' : quick ? '复制连接码' : '复制邀请'}
      </button>
      {manual && (
        <label>
          请手动复制
          <textarea
            readOnly
            aria-label={quick ? '一次性连接码' : '一次性邀请'}
            value={code}
            onFocus={(e) => e.currentTarget.select()}
          />
        </label>
      )}
    </>
  )
}

// Always show the destination before connecting to an internet address.
// The native host parses and validates the entire invitation independently.
function destination(value: string) {
  return /^PA1\|((?:[0-9]{1,3}\.){3}[0-9]{1,3}:[0-9]{1,5})\|[A-Za-z0-9_-]{120,1600}\|[A-Za-z0-9_-]{43}$/.exec(
    value.trim(),
  )?.[1]
}

export function Join({
  role,
  name,
  editName,
  join,
  clearIssue,
  pending,
  android,
}: {
  role: React.ReactNode
  name: string
  editName: (s: string) => void
  join: (code: string, confirmed?: string) => void
  clearIssue: () => void
  pending: boolean
  android: boolean
}) {
  const { run, busy, error, setError } = useAction()
  const [scanning, scan] = useState(false)
  const picker = useRef<HTMLInputElement>(null)
  const [code, fill] = useState('')
  const target = destination(code)
  function read(el: HTMLInputElement) {
    const file = el.files?.[0]
    if (!file) return
    clearIssue()
    el.value = ''
    void run(async () => {
      const raw = await readImage(file)
      const to = destination(raw)
      if (!to) throw Error('未识别到完整的连接码。')
      // Private LAN invitations keep the existing scan-and-verify flow.
      if (
        /^(?:127\.0\.0\.1:|10\.|192\.168\.|172\.(?:1[6-9]|2[0-9]|3[01])\.|100\.(?:6[4-9]|[7-9][0-9]|1[01][0-9]|12[0-7])\.)/.test(
          to,
        )
      ) {
        fill('')
        join(raw)
      } else {
        fill(raw)
      }
    })
  }
  const disabled = pending || busy || !name.trim()
  if (scanning)
    return (
      <Scanner
        close={() => scan(false)}
        onCode={(raw) => {
          if (raw.length > 2048 || !destination(raw)) return false
          fill(raw.trim())
          scan(false)
          setError('')
          return true
        }}
      />
    )
  return (
    <>
      <label>
        本机名称
        <input
          maxLength={40}
          value={name}
          onChange={(e) => {
            clearIssue()
            editName(e.target.value)
          }}
          disabled={busy || pending}
        />
      </label>
      {role}
      <input hidden type="file" ref={picker} accept="image/*" onChange={(e) => read(e.target)} />
      <label>
        连接码
        <textarea
          aria-label="连接码"
          rows={2}
          placeholder="粘贴主设备生成的整行连接码"
          maxLength={2048}
          spellCheck={false}
          autoComplete="off"
          autoCapitalize="none"
          value={code}
          disabled={pending || busy}
          onChange={(e) => {
            clearIssue()
            fill(e.target.value)
            setError('')
          }}
        />
      </label>
      {target ? (
        <p className="hint">
          请核对主设备地址 <bdi>{target}</bdi>
        </p>
      ) : code.trim() ? (
        <Problem text="请粘贴完整的连接码。" />
      ) : (
        <p className="hint">只使用自己的连接码。也可以在另一台设备的“我的设备”里添加。</p>
      )}
      <button
        className="primary"
        disabled={disabled || !target}
        onClick={() => join(code.trim(), target)}
      >
        {pending ? <Busy /> : '连接'}
      </button>
      <div className="join-options">
        {android && (
          <button
            className="quiet"
            disabled={disabled}
            onClick={() => {
              clearIssue()
              setError('')
              scan(true)
            }}
          >
            <Camera />
            扫描二维码
          </button>
        )}
        <button className="quiet" disabled={disabled} onClick={() => picker.current?.click()}>
          <ImageIcon />
          {busy ? '正在识别…' : '从图片识别'}
        </button>
      </div>
      <Problem text={error} />
    </>
  )
}
