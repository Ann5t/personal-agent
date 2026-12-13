import { useMemo } from 'react'
import { api } from './api'
import type { Reading } from './schema'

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
  return useMemo(() => {
    let base = 0
    let generation = 0
    return {
      load: () =>
        ordered(key, async () => {
          const state = await api<Cursor>({ op: 'cursor', key })
          base = state.revision
          return state.position
        }),
      save: (position: Reading) => {
        const initial = generation
        return ordered(key, async () => {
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
  }, [key])
}
