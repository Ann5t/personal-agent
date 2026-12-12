import {
  useEffect,
  useRef,
  useState,
  type ReactNode,
  type ButtonHTMLAttributes,
  type CSSProperties,
} from 'react'
import { LoaderCircle, ChevronLeft, X, Search, ChevronRight } from 'lucide-react'
import { describe } from './api'
import { useSession } from './workspace'

type Button = ButtonHTMLAttributes<HTMLButtonElement>
export function Icon({ label, children, className = '', ...rest }: Button & { label: string }) {
  return (
    <button type="button" aria-label={label} className={'icon ' + className} {...rest}>
      {children}
    </button>
  )
}
export function Row({
  icon,
  children,
  tail,
  className = '',
  ...rest
}: Button & { icon?: ReactNode; tail?: ReactNode }) {
  return (
    <button type="button" className={'row ' + className} {...rest}>
      {icon}
      <span className="row-label">{children}</span>
      {tail}
    </button>
  )
}
export function Busy() {
  return <LoaderCircle className="spinner" aria-label="正在处理" role="status" />
}
export function SearchField({
  label,
  value,
  onChange,
  focus = false,
}: {
  label: string
  value: string
  onChange: (value: string) => void
  focus?: boolean
}) {
  return (
    <div className="search-field">
      <Search />
      <input
        type="text"
        inputMode="search"
        aria-label={label}
        placeholder={label}
        autoFocus={focus}
        value={value}
        onChange={(e) => onChange(e.target.value)}
      />
      {value && (
        <Icon label="清空搜索" onClick={() => onChange('')}>
          <X />
        </Icon>
      )}
    </div>
  )
}

export function Header({
  title,
  actions,
  previous = false,
}: {
  title: string
  actions?: ReactNode
  previous?: boolean
}) {
  const { back, close } = useSession()
  return (
    <header className="panel-head">
      {previous && (
        <Icon label="返回" onClick={back}>
          <ChevronLeft />
        </Icon>
      )}
      <h2>{title}</h2>
      {actions}
      <Icon label="关闭" onClick={close}>
        <X />
      </Icon>
    </header>
  )
}
export function Empty({
  title,
  children,
  icon,
}: {
  title: string
  children?: ReactNode
  icon?: ReactNode
}) {
  return (
    <div className="empty">
      {icon}
      <h3>{title}</h3>
      {children}
    </div>
  )
}

export function DetailsRow({
  title,
  value,
  onClick,
}: {
  title: string
  value?: string
  onClick: () => void
}) {
  return (
    <Row tail={<ChevronRight />} onClick={onClick}>
      {title}
      {value && <small>{value}</small>}
    </Row>
  )
}

export function useAction() {
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(false)
  const lock = useRef(false)
  const run = async (fn: () => Promise<void>) => {
    if (lock.current) return
    setError('')
    setBusy(true)
    lock.current = true
    try {
      await fn()
    } catch (e) {
      setError(describe(e))
    } finally {
      setBusy(false)
      lock.current = false
    }
  }
  return { busy, error, setError, run }
}

export function Problem({ text }: { text: string }) {
  return text ? (
    <p className="error" role="alert">
      {text}
    </p>
  ) : null
}

export function Sheet({
  children,
  area = 'side',
  hidden = false,
  close,
}: {
  children: ReactNode
  area?: 'side' | 'popup' | 'center' | 'drawer'
  hidden?: boolean
  close: () => void
}) {
  const sheet = useRef<HTMLDivElement>(null)
  const down = useRef({ x: 0, y: 0, vertical: false, time: 0 })
  const [drag, move] = useState(0)
  useEffect(() => {
    if (hidden) return
    const prev = document.activeElement
    const node = sheet.current
    if (node && !node.contains(prev)) node.focus({ preventScroll: true })
    return () => {
      if (prev instanceof HTMLElement && prev.isConnected) prev.focus({ preventScroll: true })
    }
  }, [hidden])
  return (
    <div
      className={'layer ' + area}
      hidden={hidden}
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) close()
      }}
    >
      <div
        ref={sheet}
        tabIndex={-1}
        className="sheet"
        role="dialog"
        aria-modal={area === 'drawer' || area === 'center' ? true : undefined}
        style={{ '--drag': drag + 'px' } as CSSProperties}
        onTouchStart={(e) => {
          const p = e.touches[0]
          down.current = {
            x: p.clientX,
            y: p.clientY,
            vertical: !!(e.target as HTMLElement).closest('.grab,.panel-head'),
            time: Date.now(),
          }
        }}
        onTouchMove={(e) => {
          if (down.current.vertical) move(Math.max(0, e.touches[0].clientY - down.current.y))
        }}
        onTouchCancel={() => move(0)}
        onTouchEnd={(e) => {
          const p = e.changedTouches[0],
            start = down.current
          const dx = p.clientX - start.x,
            dy = p.clientY - start.y
          move(0)
          if (
            (start.vertical && dy > 65 && dy > Math.abs(dx)) ||
            (start.x < 38 && dx > 76 && Math.abs(dy) < 50 && Date.now() - start.time < 800)
          )
            close()
        }}
        onKeyDown={(e) => {
          if (e.key !== 'Tab' || (area === 'side' && matchMedia('(min-width: 900px)').matches))
            return
          const nodes = Array.from(
            e.currentTarget.querySelectorAll<HTMLElement>(
              'button:not([disabled]),a[href],input,textarea,select,[tabindex="0"]',
            ),
          ).filter((node) => node.offsetParent !== null)
          const a = nodes[0],
            b = nodes.at(-1)
          if (e.shiftKey && document.activeElement === a) {
            e.preventDefault()
            b?.focus()
          }
          if (!e.shiftKey && document.activeElement === b) {
            e.preventDefault()
            a?.focus()
          }
        }}
      >
        {area !== 'drawer' && (
          <div className="grab" onClick={close} aria-hidden="true">
            <span />
          </div>
        )}
        {children}
      </div>
    </div>
  )
}
