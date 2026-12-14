import { Copy, Check } from 'lucide-react'
import { useEffect, useRef, useState } from 'react'
import { Header } from './primitives'
import { useSession } from './workspace'
import { MathFormula } from './math'

export function FormulaPanel({ value }: { value: string }) {
  const { notice } = useSession()
  const view = useRef<HTMLDivElement>(null)
  const [size, zoom] = useState(0)
  const [fit, resize] = useState(100)
  const [copied, success] = useState(false)
  useEffect(() => {
    const panel = view.current
    if (!panel) return
    let active = true
    let width = 0
    const compact = () => {
      if (!active || !panel.clientWidth || !panel.querySelector('.katex')) return
      const el = panel.querySelector<HTMLElement>('.formula')!
      const initial = el.style.fontSize
      el.style.fontSize = '20px'
      width = panel.clientWidth
      const next = Math.min(100, Math.floor((100 * (width - 2)) / el.scrollWidth))
      el.style.fontSize = initial
      resize(Math.max(1, next))
    }
    const obs = new MutationObserver(() => {
      compact()
      if (document.fonts) void document.fonts.ready.then(compact)
    })
    obs.observe(panel, { childList: true, subtree: true })
    const watcher =
      typeof ResizeObserver === 'undefined'
        ? undefined
        : new ResizeObserver(() => {
            if (width !== panel.clientWidth) compact()
          })
    watcher?.observe(panel)
    window.addEventListener('resize', compact)
    compact()
    return () => {
      active = false
      obs.disconnect()
      watcher?.disconnect()
      window.removeEventListener('resize', compact)
    }
  }, [value])
  return (
    <>
      <Header title="公式" />
      <div className="panel-scroll formula-view">
        <div ref={view} style={{ fontSize: (size || fit) * 0.2 + 'px' }}>
          <MathFormula display value={value} inspect />
        </div>
        <div className="formula-size">
          <input
            type="range"
            min={Math.min(50, fit)}
            max={200}
            value={size || fit}
            aria-label="公式大小"
            onChange={(e) => zoom(e.target.valueAsNumber)}
          />
          <button type="button" className="quiet" onClick={() => zoom(0)}>
            完整显示
          </button>
        </div>
        <button
          type="button"
          className="quiet"
          onClick={async () => {
            try {
              await navigator.clipboard.writeText(value)
              success(true)
            } catch {
              notice('请在下方选择并复制公式源码。')
            }
          }}
        >
          {copied ? <Check /> : <Copy />}
          {copied ? '已复制' : '复制 LaTeX'}
        </button>
        <pre>{value}</pre>
      </div>
    </>
  )
}
