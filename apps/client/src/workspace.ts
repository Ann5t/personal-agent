import { useInterrupts } from './interrupts'
import { watchWork, type Control } from './goal-state'
import { restoreAttachments, uploads } from './api'
import type { Attachment, Upload } from './schema'
import { createContext, useContext, useEffect, useState, useRef, useCallback } from 'react'
import type { Choice, Compose, Draft, Overview, Panel, Space, Thread, Message } from './schema'
import { emptyChoice, newRequest, PROTOCOL } from './schema'
import {
  api,
  changed,
  ConnectionError,
  describe,
  ExpiredError,
  AccessLost,
  PairingRevoked,
  joiningWorkspace,
  localConnection,
} from './api'

export type Picker = 'message' | 'default' | 'space' | 'photo'
export type Notice = (text: string) => void
export type Session = ReturnType<typeof useInterrupts> & {
  consume: (control: Control) => void
  info: Overview
  connected: boolean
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
  appendShared: (key: string, text: string, files: File[]) => Promise<void>
  sending: Set<string>
  panel: (page: Panel) => void
  back: () => void
  popPanel: () => void
  canBack: boolean
  close: () => void
  showPicker: (which: Picker | null) => void
  setDrawer: (open: boolean) => void
  go: (id?: string, target?: string, query?: string) => void
  quoteTo: (project: string, answer: Message) => void
  notice: Notice
  speech: ReturnType<typeof import('./speech').useSpeech>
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
  references: [],
  choice: null,
  attachments: [],
})
async function readDraft(space: string): Promise<Compose> {
  const { uploads: files, ...draft } = await api<Draft & { uploads: Upload[] }>({
    op: 'draft',
    space: space || null,
  })
  return draft.request ? { ...draft, attachments: restoreAttachments(files || []) } : initial()
}

function useDraft(space: string, notice: Notice, enabled: boolean) {
  const sending = useRef(new Set<string>()).current
  const slots = useRef(new Map<string, Compose>())
  const stored = useRef(new Map<string, Attachment[]>())
  const queued = useRef(new Map<string, ReturnType<typeof setTimeout>>())
  const [, render] = useState(0)
  const chain = useRef(Promise.resolve())
  const failed = useRef(new Set<string>())
  // Shared-draft writes whose merged text is not in `slots`; never flush the old draft as if it saved.
  const blocked = useRef(new Set<string>())
  const enabledRef = useRef(enabled)
  enabledRef.current = enabled
  const flushRef = useRef<(key: string) => void>(() => {})
  const persist = useCallback(async (key: string, current: Compose) => {
    if (!enabledRef.current) return false
    const { attachments, originals: _originals, ...draft } = current
    const files =
      stored.current.get(key) === attachments ? undefined : await uploads(attachments, false)
    if (!enabledRef.current) return false
    await api<void>({ op: 'save_draft', space: key || null, draft, uploads: files })
    stored.current.set(key, attachments)
    failed.current.delete(key)
    return true
  }, [])
  const flush = useCallback(
    (key: string) => {
      if (!enabledRef.current || blocked.current.has(key)) return
      clearTimeout(queued.current.get(key))
      queued.current.delete(key)
      const current = slots.current.get(key)
      if (!current) return
      chain.current = chain.current
        .then(async () => {
          const saved = await persist(key, current)
          if (!saved)
            queued.current.set(
              key,
              setTimeout(() => flushRef.current(key), 190),
            )
        })
        .catch(() => {
          if (!enabledRef.current) {
            queued.current.set(
              key,
              setTimeout(() => flushRef.current(key), 190),
            )
            return
          }
          failed.current.add(key)
          notice('草稿暂未保存，请保持窗口打开。')
        })
    },
    [notice, persist],
  )
  flushRef.current = flush
  useEffect(() => {
    if (enabled)
      for (const key of new Set([...queued.current.keys(), ...failed.current])) flush(key)
  }, [enabled, flush])
  useEffect(() => {
    const all = () => {
      for (const key of new Set([...queued.current.keys(), ...failed.current])) flush(key)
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
    if (!enabled) return
    let valid = true
    if (!slots.current.has(space)) {
      readDraft(space)
        .then((comp) => {
          if (!valid || slots.current.has(space)) return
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
  }, [space, flush, notice, enabled])
  const update = useCallback(
    (change: Partial<Compose>) => {
      if (!enabledRef.current) return
      if (blocked.current.has(space)) {
        notice('上一条分享尚未保存。请清空这段草稿后重新分享；当前修改不会写入主设备。')
        return
      }
      const prev = slots.current.get(space)
      if (!prev) return
      const value = { ...prev, ...change }
      if (
        value.skill_ref &&
        !change.skill_ref &&
        value.text.split(/\s/, 1)[0] !== prev.text.split(/\s/, 1)[0]
      )
        value.skill_ref = undefined
      if (
        change.choice !== undefined &&
        (change.choice?.service !== prev.choice?.service ||
          change.choice?.model !== prev.choice?.model)
      )
        value.originals = undefined
      slots.current.set(space, value)
      render((n) => n + 1)
      clearTimeout(queued.current.get(space))
      if (
        change.attachments ||
        change.skill_ref ||
        change.references ||
        change.choice !== undefined ||
        change.goal !== undefined
      ) {
        flush(space)
      } else {
        queued.current.set(
          space,
          setTimeout(() => flush(space), 190),
        )
      }
    },
    [space, flush, notice],
  )
  const clear = useCallback((key: string) => {
    clearTimeout(queued.current.get(key))
    queued.current.delete(key)
    slots.current.set(key, initial())
    stored.current.delete(key)
    failed.current.delete(key)
    blocked.current.delete(key)
    render((n) => n + 1)
  }, [])
  const consume = useCallback(
    (control: Control) => {
      const latest = slots.current.get(space)
      if (latest?.request === control.request && latest.text === control.text) update({ text: '' })
    },
    [space, update],
  )
  const draft = slots.current.get(space)
  const saveAll = useCallback(async () => {
    for (;;) {
      for (const id of new Set([...failed.current, ...queued.current.keys()])) flush(id)
      const tail = chain.current
      await tail
      if (failed.current.size || queued.current.size || blocked.current.size)
        throw new Error('有草稿尚未保存，请先确认各端协议兼容，稍后再切换设备。')
      if (chain.current === tail) return
      // An update or event queued another flush while we waited. Wait for the new tail too.
    }
  }, [flush])
  // The draft may belong to a different project, including one not opened since launch.
  // Commit text and attachments together. A failed read or write must leave the old slot alone.
  const appendShared = useCallback(
    async (key: string, text: string, files: File[]) => {
      if (!enabledRef.current) throw new Error('主设备协议不一致，当前不能保存分享草稿。')
      if (queued.current.has(key)) flush(key)
      let writeAttempted = false
      const save = chain.current.then(async () => {
        if (!enabledRef.current) throw new Error('主设备协议不一致，当前不能保存分享草稿。')
        if (!slots.current.has(key)) {
          const previous = await readDraft(key)
          if (!enabledRef.current) throw new Error('主设备协议不一致，当前不能保存分享草稿。')
          if (!slots.current.has(key)) {
            slots.current.set(key, previous)
            stored.current.set(key, previous.attachments)
          }
        }
        const prev = slots.current.get(key)!
        if (sending.has(key)) throw new Error('这个对话正在发送，请稍后再试。')
        const merged = [prev.text, text].filter(Boolean).join('\n')
        if (merged.length > 20000) throw new Error('加上原草稿超过两万字，请换个对话。')
        const attachments = files.length
          ? [...prev.attachments, ...files.map((file) => ({ file, shared: false }))]
          : prev.attachments
        writeAttempted = true
        if (files.length) await uploads(attachments, false)
        if (!enabledRef.current) throw new Error('主设备协议不一致，分享草稿未保存。')
        if (sending.has(key) || slots.current.get(key) !== prev)
          throw new Error('草稿有变动，请重新确认。')
        const next = { ...prev, text: merged, attachments }
        if (!(await persist(key, next))) throw new Error('主设备协议不一致，分享草稿未保存。')
        slots.current.set(key, next)
        blocked.current.delete(key)
        render((n) => n + 1)
      })
      chain.current = save.catch(() => {
        if (writeAttempted) blocked.current.add(key)
      })
      await save
    },
    [persist, flush, sending],
  )
  return {
    consume,
    draft: draft || initial(),
    ready: !!draft,
    update,
    clear,
    saveAll,
    appendShared,
    sending,
  }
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
  const [unavailable, missing] = useState('')
  const [revoked, setRevoked] = useState(false)
  const [offline, setOffline] = useState(false)
  const interrupts = useInterrupts(info?.linked?.id, offline, notice)
  const watched = useRef({ key: '', ids: [] as string[] })
  const ticket = useRef(0)
  const followSent = useRef('')

  const requested = useRef(current)
  if (requested.current !== current) followSent.current = ''
  requested.current = current
  const revision = useRef(-1)
  // A local project, a restored backup and a saved pairing are not an active connection.
  const connected =
    !!info && (!!info.linked || (info.platform !== 'android' && localConnection().registered))
  const compatible = connected && info?.protocol === PROTOCOL
  const data = useDraft(current, notice, compatible)

  const refresh = useCallback(async () => {
    const key = requested.current
    const n = ++ticket.current
    let readError: unknown
    const [view, result] = await Promise.all([
      api<Overview>({ op: 'overview' }),
      key
        ? api<Thread>({
            op: 'thread',
            id: key,
            watch: watched.current.key === key ? watched.current.ids : [],
          }).catch((e) => {
            readError = e
            return undefined
          })
        : undefined,
    ])
    if (n !== ticket.current || key !== requested.current) return
    const removed = key && !view.spaces.some((s) => s.id === key)
    if (readError && !removed) throw readError
    const active = removed ? undefined : result
    watched.current = { key, ids: watchWork(active) }
    missing(removed ? key : '')
    report('')
    setOffline(false)
    setInfo(view)
    revision.current = Math.min(view.revision, active?.revision ?? view.revision)
    setThread((old) => {
      if (!active || old?.space.id !== key) return active
      const changes = new Map(active.background?.map((m) => [m.id, m]))
      const messages = mergePages(
        old.messages.map((m) => changes.get(m.id) || m),
        active.messages,
      )
      const ids = new Set(messages.map((m) => m.id))
      return {
        ...active,
        background: active.background?.filter((m) => !ids.has(m.id)),
        messages,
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
      let interrupted = false
      while (!signal.aborted) {
        try {
          if (recheck) await refresh()
          if (signal.aborted) break
          const marker = revision.current
          const rev = await changed(marker, signal)
          interrupted = false
          recheck = rev !== marker
          if (recheck) await new Promise((r) => setTimeout(r, 45))
        } catch (e) {
          if (signal.aborted) return
          if (e instanceof ConnectionError && !interrupted) {
            // A browser may cancel its outstanding poll when saving a download.
            // Confirm the link with a fresh snapshot before reporting a loss.
            interrupted = true
            recheck = true
            await new Promise((r) => setTimeout(r, 250))
            continue
          }
          if (e instanceof AccessLost && !(e instanceof PairingRevoked) && joiningWorkspace()) {
            // Let the pairing page finish applying this device's explicit grant
            // and reload. Do not dismiss it on an old workspace's final poll.
            await new Promise((r) => setTimeout(r, 250))
            recheck = true
            continue
          }
          setOffline(true)
          report(describe(e))
          if (e instanceof AccessLost) {
            ticket.current++
            setRevoked(e instanceof PairingRevoked)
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
            background: prev.background?.filter((m) => !page.messages.some((p) => p.id === m.id)),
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
    connected,
    space,
    thread: active,
    followSent,
    problem,
    unavailable,
    revoked,
    offline,
    base,
    choice,
    refresh,
    edit,
    earlier,
    ...data,
    ...interrupts,
    ready: data.ready && (!current || !!active),
  }
}
