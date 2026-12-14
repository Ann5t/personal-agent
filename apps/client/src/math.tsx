import { memo, useEffect, useRef, type ReactNode } from 'react'

import { useSession } from './workspace'

type Equation = { bare?: boolean; start: number; end: number; display: boolean; value: string }

// Chat providers emit both TeX and Markdown delimiters. Leave literal code
// alone. Keep UTF-16 offsets intact for citations returned by the provider.
const environment =
  /\\begin\{((?:align|equation|gather|alignat)\*?|aligned|alignedat|gathered|split|[pbBvV]?matrix|cases|array)\}/y
function formulas(text: string) {
  const result: Equation[] = []
  const token = /\\[^\n]|`+|~{3,}|\${1,2}/g
  for (let m; (m = token.exec(text));) {
    const open = m[0]
    if (open[0] === '`' || open[0] === '~') {
      const end = text.indexOf(open, token.lastIndex)
      if (end !== -1) token.lastIndex = end + open.length
      else if (open.length >= 3) break
      continue
    }
    if (open === '\\b') {
      environment.lastIndex = m.index
      const found = environment.exec(text)
      if (found) {
        const closing = '\\end{' + found[1] + '}'
        const last = text.indexOf(closing, environment.lastIndex)
        if (last !== -1) {
          const end = last + closing.length
          const value = text.slice(m.index, end)
          // Never take a closing delimiter on the far side of a code block.
          if (!/[\x60]|~~~/.test(value)) {
            result.push({ start: m.index, end, display: true, value, bare: true })
            token.lastIndex = end
            continue
          }
        }
      }
    }
    const close = open === '\\(' ? '\\)' : open === '\\[' ? '\\]' : open
    if (open[0] === '\\' && open === close) continue
    const start = token.lastIndex
    if (open === '$' && /\s/.test(text[start])) continue
    let j = start
    for (; j < text.length; j++) {
      if (text.startsWith(close, j)) break
      if (text[j] === '\\') j++
      else if (open === '$' && text[j] === '\n') break
    }
    if (!text.startsWith(close, j)) continue
    const end = j + close.length
    if (
      open === '$' &&
      (/\s/.test(text[j - 1]) || (/\d/.test(text[start]) && /\d/.test(text[end])))
    )
      continue
    const value = text.slice(start, j).trim()
    if (!value) continue
    result.push({ start: m.index, end, value, display: open === '$$' || open === '\\[' })
    token.lastIndex = end
  }
  return result
}

export function mathMarkdown(text: string) {
  let out = '',
    last = 0
  for (const eq of formulas(text)) {
    if (eq.bare) {
      // remark-math needs delimiters. Mark the range without changing UTF-16
      // offsets; RichAnswer reads this environment from the original source.
      out += text.slice(last, eq.start) + '$' + eq.value.slice(1, -1).replace(/[^\r\n]/g, 'x') + '$'
      last = eq.end
      continue
    }
    if (text[eq.start] !== '\\') continue
    out +=
      text.slice(last, eq.start) +
      (eq.display ? '$$' : '$ ') +
      text.slice(eq.start + 2, eq.end - 2) +
      (eq.display ? '$$' : ' $')
    last = eq.end
  }
  return out + text.slice(last)
}

export const MathFormula = memo(function MathFormula({
  value,
  display = false,
  raw,
  inspect = false,
}: {
  inspect?: boolean
  value: string
  display?: boolean
  raw?: string
}) {
  const box = useRef<HTMLSpanElement>(null)
  const session = useSession()
  const open = () => {
    if (!inspect && !box.current?.closest('button,a') && !window.getSelection()?.toString())
      session.panel({ view: 'formula', value })
  }
  useEffect(() => {
    const el = box.current
    if (!el) return
    let valid = true
    let observer: ResizeObserver | undefined
    const measure = () => {
      if (!valid || !el.clientWidth) return
      const left = el.scrollLeft > 1,
        right = el.scrollWidth - el.scrollLeft > el.clientWidth + 1
      const direction = left ? (right ? 'both' : 'left') : right ? 'right' : ''
      if (direction) el.dataset.scroll = direction
      else delete el.dataset.scroll
    }
    const fallback = () => {
      if (valid) el.textContent = raw || value
    }
    fallback()
    // Bundle fonts and layout locally, loading them only for documents with math.
    void Promise.all([import('katex'), import('katex/dist/katex.min.css')])
      .then(([{ default: katex }]) => {
        if (!valid) return
        katex.render(value, el, {
          displayMode: display,
          trust: false,
          throwOnError: true,
          maxSize: 24,
          maxExpand: 1000,
          strict: 'ignore',
        })
        if (display || el.scrollWidth > el.clientWidth + 1) {
          measure()
          el.addEventListener('scroll', measure, { passive: true })
          if (typeof ResizeObserver !== 'undefined') {
            observer = new ResizeObserver(measure)
            observer.observe(el)
            observer.observe(el.querySelector('.katex') || el)
          }
          if (document.fonts) void document.fonts.ready.then(measure)
        }
      })
      .catch(fallback)
    return () => {
      valid = false
      observer?.disconnect()
      el.removeEventListener('scroll', measure)
    }
  }, [value, display, raw])
  return (
    <span
      ref={box}
      className={display ? 'formula display-formula' : 'formula'}
      data-no-swipe=""
      role={inspect ? undefined : 'button'}
      tabIndex={inspect ? undefined : 0}
      aria-haspopup={inspect ? undefined : 'dialog'}
      onClick={inspect ? undefined : open}
      onKeyDown={
        inspect
          ? undefined
          : (e) => {
              if (e.key === 'Enter' || e.key === ' ') {
                e.preventDefault()
                open()
              }
            }
      }
    />
  )
})

export function LiteralMath({ text }: { text: string }) {
  let last = 0
  const parts: ReactNode[] = []
  for (const { start, end, display, value } of formulas(text)) {
    parts.push(
      text.slice(last, start),
      <MathFormula key={start} display={display} value={value} raw={text.slice(start, end)} />,
    )
    last = end
  }
  return (
    <div className="literal">
      {parts}
      {text.slice(last)}
    </div>
  )
}
