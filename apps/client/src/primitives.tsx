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
import { useSwipe } from './gestures'
import type { Panel } from './schema'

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
  const { back, close, canBack } = useSession()
  return (
    <header className="panel-head">
      {(previous || canBack) && (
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

// A form can own one further level (a confirmation, scanner, or picker).
// Only controls in the visible sheet participate in the unified back action.
export function BackStep({ onBack }: { onBack: () => void }) {
  return <button type="button" tabIndex={-1} hidden data-step-back onClick={onBack} />
}

export function Sheet({
  children,
  view,
  area = 'side',
  hidden = false,
  close,
}: {
  children: ReactNode
  view?: Panel['view']
  area?: 'side' | 'popup' | 'center' | 'drawer'
  hidden?: boolean
  close: () => void
}) {
  const sheet = useRef<HTMLDivElement>(null)
  // Capture before a new editor's autoFocus or the hidden parent changes
  // activeElement. A covered panel stays mounted until it is actually closed.
  const [opener] = useState(() => document.activeElement)
  const [narrow, setNarrow] = useState(() => matchMedia('(max-width: 899px)').matches)
  const down = useRef({ x: 0, y: 0, vertical: false, time: 0 })
  const [drag, move] = useState(0)
  const swipe = useSwipe(area === 'drawer' ? 'left' : 'right', close, !hidden)
  useEffect(() => {
    const query = matchMedia('(max-width: 899px)')
    const change = () => setNarrow(query.matches)
    query.addListener(change)
    return () => query.removeListener(change)
  }, [])
  useEffect(
    () => () => {
      if (
        opener instanceof HTMLElement &&
        opener.isConnected &&
        !opener.closest('[hidden],[inert]')
      ) {
        opener.focus({ preventScroll: true })
      }
    },
    [opener],
  )
  useEffect(() => {
    const node = sheet.current
    if (!hidden && node && !node.contains(document.activeElement))
      node.focus({ preventScroll: true })
  }, [hidden])
  return (
    <div
      className={'layer ' + area}
      data-view={view}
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
        aria-modal={area !== 'side' || narrow ? true : undefined}
        style={
          {
            '--drag': drag + 'px',
            translate: swipe.distance
              ? (area === 'drawer' ? -swipe.distance : Math.min(52, swipe.distance * 0.4)) + 'px 0'
              : undefined,
          } as CSSProperties
        }
        onTouchStart={(e) => {
          swipe.handlers.onTouchStart(e)
          const p = e.touches[0]
          down.current = {
            x: p.clientX,
            y: p.clientY,
            vertical:
              e.touches.length === 1 && !!(e.target as HTMLElement).closest('.grab,.panel-head'),
            time: Date.now(),
          }
        }}
        onTouchMove={(e) => {
          if (e.touches.length !== 1) down.current.vertical = false
          swipe.handlers.onTouchMove(e)
          if (!e.touches.length) return
          if (
            down.current.vertical &&
            Math.abs(e.touches[0].clientX - down.current.x) <
              Math.abs(e.touches[0].clientY - down.current.y)
          )
            move(Math.max(0, e.touches[0].clientY - down.current.y))
        }}
        onTouchCancel={() => {
          move(0)
          swipe.handlers.onTouchCancel()
        }}
        onTouchEnd={(e) => {
          const p = e.changedTouches[0],
            start = down.current
          const dx = p.clientX - start.x,
            dy = p.clientY - start.y
          move(0)
          if (start.vertical && dy > 65 && dy > Math.abs(dx)) {
            swipe.handlers.onTouchCancel()
            close()
          } else swipe.handlers.onTouchEnd(e)
        }}
        onKeyDown={(e) => {
          if (e.key !== 'Tab' || (area === 'side' && matchMedia('(min-width: 900px)').matches))
            return
          const nodes = Array.from(
            e.currentTarget.querySelectorAll<HTMLElement>(
              'button:not([disabled]),a[href],summary,input:not([disabled]),textarea:not([disabled]),select:not([disabled]),[tabindex="0"]',
            ),
          ).filter(
            (node) =>
              node.tabIndex >= 0 &&
              !node.closest('[hidden],[inert]') &&
              node.getClientRects().length > 0,
          )
          const a = nodes[0],
            b = nodes.at(-1)
          if (!a) e.preventDefault()
          if (
            e.shiftKey &&
            (document.activeElement === a || document.activeElement === e.currentTarget)
          ) {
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
