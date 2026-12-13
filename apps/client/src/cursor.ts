import { useMemo } from 'react'
import { api } from './api'
import type { Reading } from './schema'
import { useSession } from './workspace'

// A view may be reopened before the previous view's final write has returned.
// Keep unrelated books and conversations independent.
const queues = new Map<string, Promise<void>>()
function ordered<T>(key: string, work: () => Promise<T>) {
  const result = (queues.get(key) ?? Promise.resolve()).then(work)
  const finish = () => {
    if (queues.get(key) === tail) queues.delete(key)
  }
  const tail = result.then(finish, finish)
  queues.set(key, tail)
  return result
}

type Cursor = { revision: number; position: Reading | null }
type Result = { revision: number; accepted: boolean }

export function useCursor(key: string) {
  const { info } = useSession()
  const shared = !!info.shared_reading
  return useMemo(() => {
    let base = 0
    let generation = 0
    return {
      load: () =>
        ordered(key, async () => {
          if (shared) {
            const state = await api<Cursor>({ op: 'cursor', key })
            base = state.revision
            if (state.position) return state.position
          }
          // Devices keep their own bookmarks from before the host was upgraded.
          // Looking at one is not enough to publish it as a shared position.
          return api<Reading | null>({ op: 'reading', key })
        }),
      save: (position: Reading) => {
        const initial = generation
        return ordered(key, async () => {
          if (!shared) {
            const { page, anchor, offset, bottom } = position
            await api({ op: 'bookmark', key, position: { page, anchor, offset, bottom } })
            return true
          }
          if (initial !== generation) return false
          const update = await api<Result>({ op: 'save_cursor', key, base, position })
          base = update.revision
          // Drop queued writes from the same stale gesture. A later explicit
          // movement may save again without changing the visible page.
          if (!update.accepted) generation++
          return update.accepted
        })
      },
    }
  }, [key, shared])
}
