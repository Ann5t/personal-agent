import type { Message, RunStage, Thread } from './schema'

export type Budget = { currency: 'CNY' | 'USD'; total: number; call: number; search: number }
export type Limits = { fixed_effort?: boolean; calls: number; minutes: number; budget?: Budget }
export type WorkerModel = { service: string; model: string }
export type Progress = {
  engine?: 'requesting' | 'confirmed' | 'unconfirmed' | 'fallback'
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
  model?: string
  calls: number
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
  | { action: 'resume'; extra: number; add_budget?: number }
export type Control = { text: string; request: string }
export const liveRun = (stage: RunStage) =>
  ['approved', 'waiting', 'received', 'granted', 'running', 'stopping'].includes(stage)
export function workMessages(thread?: Thread) {
  return thread ? [...(thread.background || []), ...thread.messages] : []
}
export function ordinary(m: Message) {
  return (
    m.role === 'assistant' &&
    !m.details.progress &&
    (m.phase === 'running' || m.phase === 'pending')
  )
}
export function answering(thread?: Thread) {
  return workMessages(thread).filter(ordinary)
}
export function watchWork(thread?: Thread) {
  return [
    ...new Set([
      ...ongoing(thread).map((g) => g.id),
      ...answering(thread).map((g) => g.id),
      ...(thread?.runs || [])
        .filter(
          (r) =>
            liveRun(r.stage) || r.readout?.phase === 'pending' || r.readout?.phase === 'running',
        )
        .map((r) => r.ticket.message),
    ]),
  ]
}
export function ongoing(thread?: Thread) {
  return (
    workMessages(thread).filter((m) => {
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
  if (
    /^(请|都)?(先)?(停|暂停|停止|先别做|先别跑|暂停执行|不要继续|stop|pause)(一下|下|吧|工作|了)?$/.test(
      s,
    )
  )
    return 'pause'
  if (
    s.length <= 96 &&
    /^(?:请|把)?.{1,32}?(?:先别|先不|停止|取消|暂停|别再|先停|先暂停)(?:测|跑|做|生成|写|执行|测试|计算|处理|运行|了|一下|吧|掉|下)?(?:了)?(?:.{1,32}继续)?$/.test(
      s,
    ) &&
    !/(为什么|怎么|能否|如何|不要停|不能停)/.test(s)
  )
    return 'pause'
  if (
    /^(?:请|先)?(?:暂停|跳过|停止|取消)(?:这次|本次|在)?[^，。？?]{1,30}(?:复测|测试|运行|检查|计算|生成|执行)$/.test(
      text.trim(),
    )
  )
    return 'pause'
  if (/^(请)?(继续|恢复)(吧|一下|工作|刚才的工作|执行|上次的工作)?$/.test(s)) return 'resume'
  if (
    text.trim().length <= 1800 &&
    /^(?:请)?(?:补充(?:一点|个要求|要求|说明)?[，,：:]|更正[，,：:]|改一下[，,：:]|我改主意了[，,：:]|改变要求[，,：:]|接下来改成|刚才那(?:个|条|件事)(?:请)?改成|改成|换成|只改|之前的要求改为)/.test(
      text.trim(),
    )
  )
    return 'guide'
  if (
    /^(什么进度|进度(如何|怎么样|怎样|呢)?|(现在|目前)?(做|进行|跑)到哪(一步|里)?了|进展如何|查看进度|现在怎么样了|进展怎么样|进度怎么样了|还在跑吗|status)$/.test(
      s,
    )
  )
    return 'status'
  return ''
}
