import { useRef, useState, type TouchEvent } from 'react'

type Direction = 'right' | 'left'
type Origin = { x: number; y: number; id: number; axis: 'pending' | 'x' | 'y'; time: number }
const skip =
  'input,select,textarea,[contenteditable=true],audio,video,canvas,iframe,pre,table,[role=slider],[data-no-swipe],.segments'

function movable(target: EventTarget, root: HTMLElement) {
  if (
    !(target instanceof Element) ||
    target.closest(skip) ||
    window.getSelection()?.isCollapsed === false
  )
    return false
  for (let n: Element | null = target; n && n !== root; n = n.parentElement) {
    if (n.scrollWidth > n.clientWidth + 2 && /auto|scroll/.test(getComputedStyle(n).overflowX))
      return false
  }
  return true
}

// Track one contact and lock its axis before responding. Android already owns
// back gestures that start at the system edge, so allow starting in the body.
export function useSwipe(way: Direction, done: () => void, enabled = true) {
  const start = useRef<Origin | null>(null)
  const [distance, slide] = useState(0)
  const sign = way === 'right' ? 1 : -1
  const reset = () => {
    start.current = null
    slide(0)
  }
  function move(e: TouchEvent, ending: boolean) {
    const o = start.current
    if (!o) return
    const p = ending ? e.changedTouches[0] : e.touches[0]
    if (
      !enabled ||
      !p ||
      p.identifier !== o.id ||
      e.touches.length > 1 ||
      window.getSelection()?.isCollapsed === false
    ) {
      reset()
      return
    }
    const dx = (p.clientX - o.x) * sign,
      dy = Math.abs(p.clientY - o.y)
    if (o.axis === 'pending' && Math.max(Math.abs(dx), dy) > 10) o.axis = dx > dy * 1.45 ? 'x' : 'y'
    if (o.axis !== 'x') {
      if (ending) reset()
      return
    }
    if (!ending) {
      slide(Math.max(0, Math.min(dx, innerWidth)))
      return
    }
    const elapsed = Date.now() - o.time
    reset()
    if (dx > dy * 1.3 && (dx > Math.min(84, innerWidth * 0.19) || (dx >= 42 && elapsed < 280)))
      done()
  }
  return {
    distance,
    handlers: {
      onTouchStart(e: TouchEvent<HTMLElement>) {
        reset()
        if (
          !enabled ||
          !matchMedia('(max-width: 899px)').matches ||
          e.touches.length !== 1 ||
          !movable(e.target, e.currentTarget)
        )
          return
        const p = e.touches[0]
        start.current = {
          x: p.clientX,
          y: p.clientY,
          id: p.identifier,
          time: Date.now(),
          axis: 'pending',
        }
      },
      onTouchMove(e: TouchEvent) {
        move(e, false)
      },
      onTouchCancel: reset,
      onTouchEnd(e: TouchEvent) {
        move(e, true)
      },
    },
  }
}
