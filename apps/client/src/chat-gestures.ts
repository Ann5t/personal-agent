import { useEffect, useRef, useState } from 'react'
import type { Space } from './schema'

export const archiveWidth = 82
const holdMs = 410
type Slide = { id: string; x: number; open: boolean }
type Drag = { chat: Space; x: number; y: number; target?: string }
type Contact = {
  finger: number
  start: Touch
  chat: Space
  revealed: number
  mode: 'waiting' | 'moving' | 'sliding'
}

// A single touch starts as a normal tap. Movement before the hold deadline
// leaves vertical scrolling (and the drawer's left swipe) to the browser.
export function useChatGestures(
  enabled: boolean,
  spaces: Space[],
  move: (chat: Space, destination: string) => void,
  menu: (item: Space) => void,
) {
  const list = useRef<HTMLDivElement>(null)
  const [slide, setSlide] = useState<Slide | null>(null)
  const [drag, setDrag] = useState<Drag | null>(null)
  const latest = useRef({ spaces, move, menu })
  latest.current = { spaces, move, menu }
  const cancel = useRef(() => {})

  useEffect(() => {
    const root = list.current
    if (!root || !enabled) return
    let current: Contact | null = null
    let timer = 0
    let frame = 0
    let point: Drag | null = null
    let open = ''
    let origin = 0
    function reset() {
      window.clearTimeout(timer)
      cancelAnimationFrame(frame)
      current = null
      point = null
      setDrag(null)
    }
    function close() {
      reset()
      open = ''
      setSlide(null)
    }
    cancel.current = close
    function destination(chat: Space, x: number, y: number) {
      const el = document.elementFromPoint(x, y)?.closest<HTMLElement>('[data-move-to]')
      if (!el || !root?.contains(el)) return undefined
      const id = el.dataset.moveTo
      return id === (chat.parent || '') ? undefined : id
    }
    function position(chat: Space, x: number, y: number) {
      point = { chat, x, y, target: destination(chat, x, y) }
      setDrag(point)
    }
    function scroll() {
      if (!point || !root) return
      const bounds = root.getBoundingClientRect()
      if (point.x >= bounds.left && point.x < bounds.right) {
        const gap = 38
        const speed = Math.max(
          -10,
          Math.min(
            10,
            Math.min(0, point.y - bounds.top - gap) / 4 +
              Math.max(0, point.y - bounds.bottom + gap) / 4,
          ),
        )
        const before = root.scrollTop
        if (speed) root.scrollTop += speed
        if (before !== root.scrollTop) position(point.chat, point.x, point.y)
      }
      frame = requestAnimationFrame(scroll)
    }
    function start(e: TouchEvent) {
      reset()
      if (e.touches.length !== 1 || !(e.target instanceof Element)) return close()
      if (e.target.closest('.chat-archive,.chat-move')) return
      const id = e.target.closest<HTMLElement>('[data-nav-chat]')?.dataset.navChat
      const chat = latest.current.spaces.find(
        (s) => s.id === id && s.kind === 'chat' && !s.archived,
      )
      if (!chat) return close()
      if (open !== chat.id) close()
      const first = e.touches[0]
      current = {
        chat,
        start: first,
        finger: first.identifier,
        revealed: open === chat.id ? origin : 0,
        mode: 'waiting',
      }
      if (current.revealed) return
      timer = window.setTimeout(() => {
        if (!current || current.mode !== 'waiting') return
        current.mode = 'moving'
        position(chat, first.clientX, first.clientY)
        frame = requestAnimationFrame(scroll)
      }, holdMs)
    }
    function change(e: TouchEvent) {
      const state = current
      if (!state) return
      const p = e.touches[0]
      if (e.touches.length !== 1 || p.identifier !== state.finger) return close()
      const dx = p.clientX - state.start.clientX
      const dy = Math.abs(p.clientY - state.start.clientY)
      if (state.mode === 'waiting') {
        if (Math.max(Math.abs(dx), dy) < 9) return
        window.clearTimeout(timer)
        if (Math.abs(dx) < dy * 1.35) return close()
        state.mode = 'sliding'
      }
      if (e.cancelable) e.preventDefault()
      e.stopPropagation()
      if (state.mode === 'moving') position(state.chat, p.clientX, p.clientY)
      else
        setSlide({
          id: state.chat.id,
          x: Math.max(-archiveWidth * 2, Math.min(archiveWidth, dx + state.revealed)),
          open: false,
        })
    }
    function end(e: TouchEvent) {
      const state = current
      reset()
      if (!state) return
      const p = e.changedTouches[0]
      if (!p || p.identifier !== state.finger || e.touches.length) return close()
      if (state.mode === 'waiting' && !state.revealed) return
      if (e.cancelable) e.preventDefault()
      e.stopPropagation()
      if (state.mode === 'sliding') {
        const dx = p.clientX - state.start.clientX
        if (state.revealed === 0 ? Math.abs(dx) >= 36 : dx * Math.sign(state.revealed) > -24) {
          open = state.chat.id
          origin = state.revealed || (dx < 0 ? -archiveWidth * 2 : archiveWidth)
          setSlide({ id: open, x: origin, open: true })
          return
        }
      }
      close()
      if (state.mode === 'moving') {
        if (Math.hypot(p.clientX - state.start.clientX, p.clientY - state.start.clientY) < 14) {
          latest.current.menu(state.chat)
          return
        }
        const target = destination(state.chat, p.clientX, p.clientY)
        if (target !== undefined) latest.current.move(state.chat, target)
      }
    }
    // React's delegated touchmove is passive. Intercept only after the
    // gesture has committed so a held row can travel vertically on Android.
    root.addEventListener('touchstart', start, { passive: true })
    root.addEventListener('touchmove', change, { passive: false })
    root.addEventListener('touchend', end, { passive: false })
    root.addEventListener('touchcancel', close)
    window.addEventListener('blur', close)
    return () => {
      window.clearTimeout(timer)
      cancelAnimationFrame(frame)
      root.removeEventListener('touchstart', start)
      root.removeEventListener('touchmove', change)
      root.removeEventListener('touchend', end)
      root.removeEventListener('touchcancel', close)
      window.removeEventListener('blur', close)
    }
  }, [enabled])
  return { list, slide, drag, clear: () => cancel.current() }
}
