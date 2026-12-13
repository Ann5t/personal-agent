import { restoreAttachments, uploads } from './api'
import type { Attachment, Upload } from './schema'
import { createContext, useContext, useEffect, useState, useRef, useCallback } from 'react'
import type { Choice, Compose, Draft, Overview, Panel, Space, Thread, Message } from './schema'
import { emptyChoice, newRequest } from './schema'
import { api, changed, describe, ExpiredError, AccessLost } from './api'

export type Picker = 'message' | 'default' | 'space'
export type Notice = (text: string) => void
export type Session = {
  info: Overview
  space?: Space
  thread?: Thread
  draft: Compose
  ready: boolean
  followSent: { current: string }
  base: Choice
  choice: Choice
  offline: boolean
  picker: Picker | null
  update: (change: Partial<Compose>) => void
  clear: (key: string) => void
  panel: (page: Panel) => void
  back: () => void
  close: () => void
  showPicker: (which: Picker | null) => void
  setDrawer: (open: boolean) => void
  go: (id?: string, target?: string) => void
  quoteTo: (project: string, answer: Message) => void
  notice: Notice
  refresh: () => Promise<void>
  saveAll: () => Promise<void>
  edit: (op: string, data: object, space?: Space) => Promise<Space>
  focus: () => void
  target: string
  reached: () => void
  earlier: () => Promise<void>
}

export const Context = createContext<Session | null>(null)
export const useSession = () => useContext(Context)!
const initial = (): Compose => ({
  request: newRequest(),
  text: '',
  quote: '',
  reference: null,
  choice: null,
  attachments: [],
})
export function useDraft(space: string, notice: Notice) {
  const slots = useRef(new Map<string, Compose>())
  const stored = useRef(new Map<string, Attachment[]>())
  const queued = useRef(new Map<string, ReturnType<typeof setTimeout>>())
  const [, render] = useState(0)
  const chain = useRef(Promise.resolve())
  const failed = useRef(new Set<string>())
  const flush = useCallback(
    (key: string) => {
      clearTimeout(queued.current.get(key))
      queued.current.delete(key)
      const current = slots.current.get(key)
      if (!current) return
      const { request, text, quote, choice, reference } = current
      chain.current = chain.current
        .then(async () => {
          const files =
            stored.current.get(key) === current.attachments
              ? undefined
              : await uploads(current.attachments, false)
          await api<void>({
            op: 'save_draft',
            space: key || null,
            draft: {
              request,
              text,
              quote,
              ...(current.quote_from ? { quote_from: current.quote_from } : {}),
              reference,
              choice,
              ...(current.goal ? { goal: current.goal } : {}),
            },
            uploads: files,
          })
          stored.current.set(key, current.attachments)
          failed.current.delete(key)
        })
        .catch(() => {
          failed.current.add(key)
          notice('草稿暂未保存，请保持窗口打开。')
        })
    },
    [notice],
  )
  useEffect(() => {
    const all = () => {
      for (const key of queued.current.keys()) flush(key)
    }
    document.addEventListener('visibilitychange', all)
    window.addEventListener('pagehide', all)
    return () => {
      all()
      document.removeEventListener('visibilitychange', all)
      window.removeEventListener('pagehide', all)
    }
  }, [flush])
  useEffect(() => {
    let valid = true
    if (!slots.current.has(space)) {
      api<Draft & { uploads: Upload[] }>({ op: 'draft', space: space || null })
        .then((d) => {
          if (!valid || slots.current.has(space)) return
          const { uploads: files, ...draft } = d
          const comp = d.request
            ? { ...draft, attachments: restoreAttachments(files || []) }
            : initial()
          slots.current.set(space, comp)
          stored.current.set(space, comp.attachments)
          render((x) => x + 1)
        })
        .catch((e) => {
          if (valid) notice(describe(e))
        })
    }
    return () => {
      valid = false
      if (queued.current.has(space)) flush(space)
    }
  }, [space, flush, notice])
  const update = useCallback(
    (change: Partial<Compose>) => {
      const prev = slots.current.get(space)
      if (!prev) return
      const value = { ...prev, ...change }
      slots.current.set(space, value)
      render((n) => n + 1)
      clearTimeout(queued.current.get(space))
      queued.current.set(
        space,
        setTimeout(() => flush(space), 220),
      )
    },
    [space, flush],
  )
  const clear = useCallback((key: string) => {
    clearTimeout(queued.current.get(key))
    queued.current.delete(key)
    slots.current.set(key, initial())
    stored.current.delete(key)
    failed.current.delete(key)
    render((n) => n + 1)
  }, [])
  const draft = slots.current.get(space)
  const saveAll = useCallback(async () => {
    for (const id of new Set([...failed.current, ...queued.current.keys()])) flush(id)
    await chain.current
    if (failed.current.size) throw new Error('有草稿尚未保存，请稍后再切换设备。')
  }, [flush])
  return { draft: draft || initial(), ready: !!draft, update, clear, saveAll }
}

const mergePages = (a: Message[], b: Message[]) => {
  const ids = new Set(b.map((m) => m.id))
  return [...a.filter((m) => !ids.has(m.id)), ...b]
}
const mergeRuns = (a: Thread, b: Thread) => {
  const all = new Map((a.runs || []).map((x) => [x.ticket.id, x]))
  for (const x of b.runs || []) all.set(x.ticket.id, x)
  return Array.from(all.values())
}

export function useWorkspace(current: string, notice: Notice) {
  const [info, setInfo] = useState<Overview>()
  const [thread, setThread] = useState<Thread>()
  const [problem, report] = useState('')
  const [offline, setOffline] = useState(false)
  const ticket = useRef(0)
  const followSent = useRef('')

  const requested = useRef(current)
  if (requested.current !== current) followSent.current = ''
  requested.current = current
  const revision = useRef(-1)
  const data = useDraft(current, notice)

  const refresh = useCallback(async () => {
    const key = requested.current
    const n = ++ticket.current
    const [view, active] = await Promise.all([
      api<Overview>({ op: 'overview' }),
      key ? api<Thread>({ op: 'thread', id: key }) : undefined,
    ])
    if (n !== ticket.current || key !== requested.current) return
    report('')
    setOffline(false)
    setInfo(view)
    revision.current = Math.min(view.revision, active?.revision ?? view.revision)
    setThread((old) => {
      if (!active || old?.space.id !== key) return active
      return {
        ...active,
        messages: mergePages(old.messages, active.messages),
        runs: mergeRuns(old, active),
        has_earlier: old.has_earlier,
      }
    })
  }, [])

  useEffect(() => {
    const abort = new AbortController()
    const signal = abort.signal
    async function sync() {
      let recheck = true
      while (!signal.aborted) {
        try {
          if (recheck) await refresh()
          if (signal.aborted) break
          const marker = revision.current
          const rev = await changed(marker, signal)
          recheck = rev !== marker
          if (recheck) await new Promise((r) => setTimeout(r, 45))
        } catch (e) {
          if (signal.aborted) return
          setOffline(true)
          report(describe(e))
          if (e instanceof AccessLost) {
            setInfo(undefined)
            setThread(undefined)
            return
          }
          if (e instanceof ExpiredError) return
          await new Promise((r) => setTimeout(r, 1600))
          recheck = true
        }
      }
    }
    void sync()
    return () => abort.abort()
  }, [current, refresh])
  const earlier = useCallback(async () => {
    if (!thread?.has_earlier || thread.space.id !== current) return
    const page = await api<Thread>({ op: 'thread', id: current, before: thread.messages[0]?.id })
    setThread((prev) =>
      prev?.space.id !== current
        ? prev
        : {
            ...prev,
            messages: mergePages(page.messages, prev.messages),
            runs: mergeRuns(page, prev),
            has_earlier: page.has_earlier,
          },
    )
  }, [current, thread])
  const active = thread?.space.id === current ? thread : undefined
  const space = info?.spaces.find((s) => s.id === current)
  const base = space?.defaults.service ? space.defaults : info?.defaults || emptyChoice
  const choice = data.draft.choice || base
  const edit = async (op: string, fields: object, selected = space) => {
    if (!selected) throw new Error('请先打开项目或对话。')
    const result = await api<Space>({
      op: 'edit',
      id: selected.id,
      revision: selected.revision,
      edit: { op, ...fields },
    })
    await refresh()
    return result
  }
  return {
    info,
    space,
    thread: active,
    followSent,
    problem,
    offline,
    base,
    choice,
    refresh,
    edit,
    earlier,
    ...data,
    ready: data.ready && (!current || !!active),
  }
}
