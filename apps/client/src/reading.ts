import { useLayoutEffect, useRef, useState } from 'react'
import { api, describe } from './api'
import type { Reading } from './schema'
import { useSession } from './workspace'

// The anchor follows a message, so a narrower screen or new messages above it
// do not invalidate a stored scrollTop.
function visiblePosition(el: HTMLElement, bottom: boolean): Reading {
  const top = el.getBoundingClientRect().top
  const node = bottom
    ? undefined
    : Array.from(el.querySelectorAll<HTMLElement>('[data-message]')).find(
        (n) => n.getBoundingClientRect().bottom > top,
      )
  return {
    bottom,
    page: 0,
    anchor: node?.dataset.message || '',
    offset: node ? Math.round(node.getBoundingClientRect().top - top) : 0,
  }
}
export function useReading(scope: string) {
  const { thread, ready, target, reached, earlier, notice } = useSession()
  const key = 'chat:' + scope
  const [saved, setSaved] = useState<Reading | null | undefined>(scope ? undefined : null)
  const pending = useRef<Reading | null>(null)
  const timer = useRef<number | undefined>(undefined)
  const lastWrite = useRef('')
  function flush() {
    clearTimeout(timer.current)
    const position = pending.current
    if (!position) return
    pending.current = null
    const serialized = JSON.stringify(position)
    if (serialized === lastWrite.current) return
    lastWrite.current = serialized
    void api({ op: 'bookmark', key, position }).catch(() => {
      lastWrite.current = ''
    })
  }
  useLayoutEffect(() => {
    if (!scope) return
    const cancel = new AbortController()
    api<Reading | null>({ op: 'reading', key }, cancel.signal)
      .then((position) => {
        if (cancel.signal.aborted) return
        lastWrite.current = JSON.stringify(position)
        setSaved(position)
      })
      .catch(() => {
        if (!cancel.signal.aborted) setSaved(null)
      })
    const hide = () => {
      if (document.hidden) flush()
    }
    document.addEventListener('visibilitychange', hide)
    window.addEventListener('pagehide', flush)
    return () => {
      cancel.abort()
      document.removeEventListener('visibilitychange', hide)
      window.removeEventListener('pagehide', flush)
      flush()
    }
  }, [key])
  const scroll = useRef<HTMLDivElement>(null)
  const prev = useRef({ height: 0, top: 0, first: '', last: '', initial: true })
  const busy = useRef(false)
  const [away, setAway] = useState(false)
  const bottom = useRef(true)
  const items = thread?.messages || []
  const latest = items.at(-1)
  function read() {
    const el = scroll.current
    if (!el) return
    bottom.current = el.scrollHeight - el.scrollTop - el.clientHeight < 60
    setAway(!bottom.current)
    if (scope && !prev.current.initial && !target && items.length) {
      pending.current = visiblePosition(el, bottom.current)
      clearTimeout(timer.current)
      timer.current = window.setTimeout(flush, 210)
    }
    prev.current.top = el.scrollTop
  }
  async function more() {
    if (busy.current) return
    busy.current = true
    try {
      await earlier()
    } catch (e) {
      notice(describe(e))
    } finally {
      busy.current = false
    }
  }
  useLayoutEffect(() => {
    const el = scroll.current
    if (!el || !ready || saved === undefined) return
    const last = prev.current
    // A stream update can render between a touch scroll and its scroll event.
    // Compare the live offset before following the last message again.
    if (el.scrollTop + 1 < last.top) bottom.current = false
    let moved = false
    if (target) {
      const node = Array.from(el.querySelectorAll<HTMLElement>('[data-message]')).find(
        (n) => n.dataset.message === target,
      )
      if (node) {
        node.scrollIntoView({ block: 'center' })
        node.classList.remove('found')
        void node.offsetWidth
        node.classList.add('found')
        reached()
        moved = true
      } else if (thread?.has_earlier) void more()
      else if (items.length) reached()
    }
    if (!moved) {
      if (last.initial) {
        const anchor =
          saved?.anchor && !saved.bottom
            ? Array.from(el.querySelectorAll<HTMLElement>('[data-message]')).find(
                (n) => n.dataset.message === saved.anchor,
              )
            : null
        if (anchor && saved) {
          const offset = Math.max(
            -anchor.offsetHeight + 16,
            Math.min(el.clientHeight - 16, saved.offset),
          )
          el.scrollTop +=
            anchor.getBoundingClientRect().top - el.getBoundingClientRect().top - offset
        } else if (saved?.anchor && !saved.bottom && thread?.has_earlier && !target) {
          void more()
          return
        } else el.scrollTop = el.scrollHeight
      } else if (last.first && items[0]?.id !== last.first)
        el.scrollTop = last.top + el.scrollHeight - last.height
      else if (bottom.current || (latest?.id !== last.last && latest?.role === 'user'))
        el.scrollTop = el.scrollHeight
    }
    prev.current = {
      first: items[0]?.id || '',
      last: latest?.id || '',
      height: el.scrollHeight,
      top: el.scrollTop,
      initial: false,
    }
    read()
  }, [thread, ready, target, saved])
  useLayoutEffect(() => {
    const el = scroll.current
    if (!el) return
    const observer = new ResizeObserver(() => {
      if (bottom.current && el.scrollTop + 1 >= prev.current.top) el.scrollTop = el.scrollHeight
    })
    observer.observe(el)
    return () => observer.disconnect()
  }, [])

  return { scroll, read, away, more }
}
