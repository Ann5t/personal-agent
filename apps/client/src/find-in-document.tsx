import { useEffect, useRef, useState } from 'react'
import { ArrowUp, ArrowDown, X } from 'lucide-react'
import { describe } from './api'
import { Icon, BackStep } from './primitives'

type Page<T> = { hits: T[]; next?: number | null }

// Iterate on demand. A search of a large document should not preload every
// page, change the reading position as the user types, or outlive the panel.
export function FindInDocument<T>({
  label,
  start = 0,
  read,
  select,
  close,
  unit = '处',
}: {
  label: string
  start?: number
  read: (term: string, from: number, signal: AbortSignal) => Promise<Page<T>>
  select: (value: T | undefined, term: string) => void
  close: () => void
  unit?: string
}) {
  const [query, type] = useState('')
  const [index, setIndex] = useState(-1)
  const [hits, store] = useState<T[]>([])
  const [next, cursor] = useState<number | null>(start)
  const [problem, fail] = useState('')
  const [busy, searching] = useState(false)
  const running = useRef<AbortController | null>(null)
  const term = query.trim()
  useEffect(() => () => running.current?.abort(), [])
  const reset = (value: string) => {
    running.current?.abort()
    running.current = null
    type(value)
    setIndex(-1)
    store([])
    cursor(start)
    fail('')
    searching(false)
    select(undefined, '')
  }
  function show(n: number, items = hits) {
    setIndex(n)
    select(items[n], term)
  }
  const forward = async () => {
    if (!term || running.current) return
    if (index + 1 < hits.length) {
      show(index + 1)
      return
    }
    if (next === null) return
    const stop = new AbortController()
    running.current = stop
    searching(true)
    fail('')
    try {
      let from: number | null = next
      while (from !== null) {
        const page: Page<T> = await read(term, from, stop.signal)
        if (stop.signal.aborted) return
        if (page.next != null && page.next <= from) throw new Error('无法继续查找。')
        from = page.next ?? null
        cursor(from)
        if (page.hits.length) {
          const items = hits.concat(page.hits)
          store(items)
          show(index + 1, items)
          return
        }
      }
    } catch (error) {
      if (!stop.signal.aborted) fail(describe(error))
    } finally {
      if (!stop.signal.aborted) {
        running.current = null
        searching(false)
      }
    }
  }
  return (
    <div className="find-document">
      <BackStep onBack={close} />
      <form
        role="search"
        onSubmit={(e) => {
          e.preventDefault()
          void forward()
        }}
      >
        <input
          type="search"
          inputMode="search"
          enterKeyHint="search"
          value={query}
          onChange={(e) => reset(e.target.value)}
          placeholder={label}
          aria-label={label}
          maxLength={256}
          autoFocus
        />
        <Icon label="上一处匹配" disabled={index < 1 || busy} onClick={() => show(index - 1)}>
          <ArrowUp />
        </Icon>
        <Icon
          label={index < 0 ? '查找' : '下一处匹配'}
          type="submit"
          disabled={busy || !term || (next === null && index + 1 >= hits.length)}
        >
          <ArrowDown />
        </Icon>
        <Icon label="收起查找" onClick={close}>
          <X />
        </Icon>
      </form>
      <div role="status" className="hint">
        {problem ||
          (busy
            ? '查找中…'
            : index >= 0
              ? '第 ' +
                (index + 1) +
                ' ' +
                unit +
                (next === null ? '，共 ' + hits.length + ' ' + unit : '')
              : next === null
                ? '在可读文字中未找到'
                : '')}
      </div>
    </div>
  )
}
