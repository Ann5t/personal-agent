import { useCallback, useEffect, useRef, useState } from 'react'
import { describe } from './api'
import { remote } from './live-list'
import type { Choice } from './schema'

export type Point = { x: number; y: number }
export type Command =
  | { action: 'open'; url: string }
  | { action: 'key'; key: string }
  | { action: 'type'; text: string }
  | { action: 'size'; wide: boolean }
  | { action: 'back' | 'reload' | 'power' }
  | ({ action: 'click'; double?: boolean; right?: boolean } & Point)
  | ({ action: 'move' } & Point)
  | ({ action: 'drag'; to_x: number; to_y: number } & Point)
  | ({ action: 'scroll'; dy: number } & Point)
export type Frame = { width: number; height: number; site: string; image: string; private: boolean }
export type ScreenState = {
  number: number
  revision: number
  frame: Frame | null
  count: number
  last: number | null
  hidden: boolean
  busy: boolean
  private: boolean
  mine: boolean
  held: boolean
  fresh: boolean
  note: string
  plan: {
    matches: boolean
    nonce: string
    working: boolean
    reason: string
    action: Command | null
  } | null
}

export function useLive(session: string, viewer: string, visible: boolean, end: () => void) {
  const [current, show] = useState<ScreenState>()
  const [error, fail] = useState('')
  const [offline, stop] = useState(false)
  const [pending, lock] = useState(false)
  const [round, reset] = useState(0)
  const held = useRef(false)
  const generation = useRef(0)
  const state = useRef<ScreenState | undefined>(undefined)
  const poll = useRef<() => void>(() => {})
  const clear = useCallback(() => {
    state.current = undefined
    show(undefined)
  }, [])
  useEffect(() => {
    if (!visible) return
    let timer = 0
    let attempt = 0
    let closed = false
    let controller: AbortController | undefined
    const cancel = () => {
      generation.current++
      window.clearTimeout(timer)
      controller?.abort()
      held.current = false
      lock(false)
    }
    const refresh = async () => {
      if (closed || document.hidden || held.current) return
      window.clearTimeout(timer)
      controller?.abort()
      controller = new AbortController()
      const ticket = ++generation.current
      const previous = state.current
      const sent = Date.now()
      const limit = window.setTimeout(() => {
        if (generation.current === ticket) controller?.abort()
      }, 5300)
      try {
        const value = await remote<ScreenState>(
          { kind: 'view', session, viewer, known: previous?.frame ? previous.number : 0 },
          controller.signal,
        )
        if (closed || ticket !== generation.current) return
        if (!value.frame && !value.hidden && previous?.number === value.number)
          value.frame = previous.frame
        if (value.hidden || Date.now() - sent > 4800) value.frame = null
        if (attempt > 0) fail('')
        attempt = 0
        state.current = value
        show(value)
      } catch (e) {
        if (closed || ticket !== generation.current) return
        clear()
        attempt++
        fail(describe(e))
        if (attempt >= 3) {
          stop(true)
          return
        }
      } finally {
        window.clearTimeout(limit)
      }
      if (!closed && ticket === generation.current) {
        const delay = attempt
          ? 1400
          : state.current?.busy
            ? 170
            : state.current?.hidden
              ? 1200
              : 440
        timer = window.setTimeout(refresh, delay)
      }
    }
    const leave = () => {
      cancel()
      const mine = state.current?.mine
      clear()
      if (mine) void remote({ kind: 'leave', session, viewer }).catch(() => {})
    }
    const changed = () => {
      if (document.hidden) leave()
      else {
        attempt = 0
        stop(false)
        void refresh()
      }
    }
    document.addEventListener('visibilitychange', changed)
    window.addEventListener('pagehide', leave)
    poll.current = () => void refresh()
    stop(false)
    void refresh()
    return () => {
      closed = true
      document.removeEventListener('visibilitychange', changed)
      window.removeEventListener('pagehide', leave)
      poll.current = () => {}
      leave()
    }
  }, [session, viewer, visible, clear, round])
  const act = async (
    change: Record<string, unknown>,
    ask?: { choice: Choice; endpoint: string; task: string },
  ) => {
    if (
      !visible ||
      document.hidden ||
      !current ||
      held.current ||
      state.current?.revision !== current.revision
    )
      return
    const rev = current.revision
    const message = ask
      ? {
          kind: 'suggest',
          request: { session, viewer, revision: rev, number: current.number, ...ask },
        }
      : { kind: 'control', session, viewer, revision: rev, change }
    const ticket = ++generation.current
    held.current = true
    lock(true)
    fail('')
    let ended = false
    const abort = new AbortController()
    const limit = window.setTimeout(() => abort.abort(), 8000)
    try {
      await remote(message, abort.signal)
      if (ticket !== generation.current) return
      if (change.kind === 'end') {
        ended = true
        clear()
        end()
        return
      }
      if (change.kind === 'take' || change.kind === 'give') clear()
    } catch (e) {
      if (ticket !== generation.current) return
      clear()
      fail(describe(e))
    } finally {
      window.clearTimeout(limit)
      if (ticket === generation.current) {
        held.current = false
        lock(false)
        if (!ended) poll.current()
      }
    }
  }
  return {
    current,
    error,
    pending,
    offline,
    act,
    retry: () => {
      fail('')
      reset((v) => v + 1)
    },
    fail,
  }
}
