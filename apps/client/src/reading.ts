import { useLayoutEffect, useRef, useState } from 'react'
import { describe } from './api'
import type { Reading } from './schema'
import { useSession } from './workspace'
import { useCursor } from './cursor'

const messages = (el: HTMLElement) => Array.from(el.querySelectorAll<HTMLElement>('[data-message]'))
const blocks = (node: HTMLElement) =>
  Array.from(node.querySelectorAll<HTMLElement>('.markup > *, .literal'))

function visiblePosition(el: HTMLElement, bottom: boolean): Reading | null {
  const top = el.getBoundingClientRect().top
  const nodes = messages(el)
  const node = bottom ? nodes.at(-1) : nodes.find((n) => n.getBoundingClientRect().bottom > top + 1)
  if (!node?.dataset.message) return null
  const position: Reading = { bottom, page: 0, anchor: node.dataset.message, offset: 0 }
  if (bottom) return position
  position.offset = Math.round(node.getBoundingClientRect().top - top)
  if (position.offset < 0) {
    const children = blocks(node)
    const selected = children.findIndex((n) => n.getBoundingClientRect().bottom > top + 1)
    if (selected >= 0) {
      const rect = children[selected].getBoundingClientRect()
      position.paragraph = {
        index: selected,
        height: Math.max(1, Math.round(rect.height)),
        offset: Math.round(rect.top - top),
      }
    }
  }
  return position
}

function restore(el: HTMLElement, position: Reading) {
  const node = messages(el).find((n) => n.dataset.message === position.anchor)
  if (!node) return false
  const top = el.getBoundingClientRect().top
  if (position.bottom) {
    // A new turn arrived while the conversation was closed. Keep the last
    // thing seen near the top so the first new reply stays within reach.
    el.scrollTop += node.getBoundingClientRect().bottom - top - Math.min(145, el.clientHeight * 0.3)
    return true
  }
  const { paragraph } = position
  const block = paragraph && blocks(node)[paragraph.index]
  if (paragraph && block) {
    const rect = block.getBoundingClientRect()
    const offset =
      paragraph.offset < 0
        ? (paragraph.offset * Math.round(rect.height)) / paragraph.height
        : Math.min(el.clientHeight - 16, paragraph.offset)
    el.scrollTop += rect.top - top - offset
  } else {
    const offset = Math.max(
      -node.offsetHeight + 16,
      Math.min(el.clientHeight - 16, position.offset),
    )
    el.scrollTop += node.getBoundingClientRect().top - top - offset
  }
  return true
}

export function useReading(scope: string) {
  const { thread, ready, target, reached, earlier, notice, followSent } = useSession()
  const cursor = useCursor('chat:' + scope)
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
    void cursor
      .save(position)
      .then((accepted) => {
        if (!accepted) {
          lastWrite.current = ''
          notice('另一台设备也在阅读。继续滑动会记录这里。')
        }
      })
      .catch(() => {
        lastWrite.current = ''
        notice('暂时无法保存阅读位置。')
      })
  }
  useLayoutEffect(() => {
    if (!scope) return
    let valid = true
    cursor
      .load()
      .then((position) => {
        if (!valid) return
        lastWrite.current = JSON.stringify(position)
        setSaved(position)
      })
      .catch(() => {
        if (valid) setSaved(null)
      })
    const hide = () => {
      if (document.hidden) flush()
    }
    document.addEventListener('visibilitychange', hide)
    window.addEventListener('pagehide', flush)
    return () => {
      valid = false
      document.removeEventListener('visibilitychange', hide)
      window.removeEventListener('pagehide', flush)
      flush()
    }
  }, [cursor])
  const scroll = useRef<HTMLDivElement>(null)
  const prev = useRef({ top: 0, last: '', size: 0, initial: true, place: null as Reading | null })
  const busy = useRef(false)
  const [away, setAway] = useState(false)
  const [incoming, setIncoming] = useState(false)
  const bottom = useRef(true)
  const items = thread?.messages || []
  const tail = items.at(-1)
  // Programmatic jumps, returning from a citation and relayouts must not
  // silently publish a different device's position.
  function measure(el: HTMLDivElement, save = false) {
    bottom.current = el.scrollHeight - el.scrollTop - el.clientHeight < 48
    setAway(!bottom.current)
    if (bottom.current) setIncoming(false)
    const place = visiblePosition(el, bottom.current)
    prev.current.place = place
    prev.current.top = el.scrollTop
    if (save && place && scope && !prev.current.initial && !target) {
      pending.current = place
      clearTimeout(timer.current)
      timer.current = window.setTimeout(flush, 210)
    }
  }
  function read() {
    const el = scroll.current
    if (el && Math.abs(el.scrollTop - prev.current.top) > 0.5) measure(el, true)
  }
  function latest() {
    const el = scroll.current
    if (!el) return
    el.scrollTop = el.scrollHeight
    measure(el, true)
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
    if (!last.initial && Math.abs(last.top - el.scrollTop) > 0.5) measure(el, true)
    const local = !!followSent.current && items.some((m) => m.id === followSent.current)
    let moved = false
    if (target) {
      const node = messages(el).find((n) => n.dataset.message === target)
      if (node) {
        node.scrollIntoView({ block: 'center' })
        node.classList.remove('found')
        void node.offsetWidth
        node.classList.add('found')
        reached()
        moved = true
      } else if (thread?.has_earlier) {
        void more()
        return
      } else if (items.length) reached()
    }
    if (local) {
      followSent.current = ''
      el.scrollTop = el.scrollHeight
    } else if (!moved) {
      if (last.initial) {
        const resume = saved?.anchor && (!saved.bottom || saved.anchor !== tail?.id)
        if (resume && saved && restore(el, saved)) {
          if (saved.bottom) setIncoming(true)
        } else if (resume && thread?.has_earlier) {
          void more()
          return
        } else el.scrollTop = el.scrollHeight
      } else if (bottom.current) el.scrollTop = el.scrollHeight
      else {
        if (last.place) restore(el, last.place)
        if (tail && (tail.id !== last.last || tail.body.length > last.size)) setIncoming(true)
      }
    }
    last.initial = false
    last.last = tail?.id || ''
    last.size = tail?.body.length || 0
    measure(el, local)
  }, [thread, ready, target, saved])
  useLayoutEffect(() => {
    const el = scroll.current
    if (!el) return
    const observer = new ResizeObserver(() => {
      const last = prev.current
      if (last.initial || Math.abs(el.scrollTop - last.top) > 0.5) return
      if (bottom.current) el.scrollTop = el.scrollHeight
      else if (last.place) restore(el, last.place)
      measure(el)
    })
    observer.observe(el)
    if (el.firstElementChild) observer.observe(el.firstElementChild)
    return () => observer.disconnect()
  }, [])
  return { scroll, read, away, more, incoming, latest }
}
