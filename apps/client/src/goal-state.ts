import type { Thread } from './schema'

export type Limits = { calls: number; minutes: number }
export type WorkerModel = { service: string; model: string }
export type Progress = {
  worker?: WorkerModel
  used: number
  limits: Limits
  deadline: number
  changed: number
  latest_guidance?: string
  revision: number
  state: 'working' | 'waiting' | 'done' | 'paused' | 'stopped'
  label: string
  sources: number
}
export type Step = {
  title: string
  role: 'contributor' | 'coordinator'
  state: 'active' | 'returned' | 'failed' | 'interrupted'
  started: number
  ended: number | null
  result: string
  revision: number
}
export type Goal = {
  title: string
  progress: Progress
  steps: Step[]
  guidance: { text: string; at: number; revision: number }[]
}
export type Action =
  | { action: 'pause' | 'stop' }
  | { action: 'guide'; text: string }
  | { action: 'resume'; extra: number }
export function ongoing(thread?: Thread) {
  return (
    thread?.messages.filter((m) => {
      const state = m.details.progress?.state
      return state && state !== 'done' && state !== 'stopped'
    }) || []
  )
}

// Exact, short controls open a picker. Ambiguous language is never an
// automatic approval or stop. Regular questions are still sent as written.
export function controlIntent(text: string) {
  const s = text
    .trim()
    .replace(/[\s。，？?！!.]/g, '')
    .toLowerCase()
  if (/^(请|都)?(先)?(停|暂停|停止)(一下|下|吧|工作)?$/.test(s)) return 'pause'
  if (
    /^(什么进度|进度(如何|怎么样|怎样|呢)?|(现在|目前)?(做|进行|跑)到哪(一步|里)?了|进展如何|查看进度|status)$/.test(
      s,
    )
  )
    return 'status'
  return ''
}
