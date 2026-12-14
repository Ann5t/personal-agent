import { useCallback, useEffect, useRef, useState } from 'react'
import { Check } from 'lucide-react'
import { api, describe, ConnectionError } from './api'
import { date } from './schema'
import { useSession } from './workspace'

type StopAction =
  | { kind: 'pause' | 'end'; revision: number }
  | { kind: 'answer' }
  | { kind: 'skip' | 'stop'; fingerprint: string }
type Request = { id: string; action: StopAction; label: string }
type Receipt = { key: string; request: Request; at: number; receipt?: string | null }

export function useInterrupts(
  host: string | undefined,
  offline: boolean,
  notice: (msg: string) => void,
) {
  const [entries, set] = useState<Receipt[]>([])
  const seq = useRef(0)
  const check = useCallback(async (op: string, data: object = {}) => {
    const version = ++seq.current
    const items = await api<Receipt[]>({ op, ...data })
    if (version === seq.current) set(items)
  }, [])
  const pending = entries.some((it) => !it.receipt)
  useEffect(() => {
    if (!host) {
      set([])
      return
    }
    const poll = () => {
      void check('interrupts').catch(() => {})
    }
    poll()
    const timer = pending ? window.setInterval(poll, 1700) : undefined
    window.addEventListener('focus', poll)
    return () => {
      seq.current++
      clearInterval(timer)
      window.removeEventListener('focus', poll)
    }
  }, [host, pending, check, offline])
  async function interrupt<T>(request: Request, send: () => Promise<T>): Promise<T | undefined> {
    if (!offline || !host) {
      try {
        return await send()
      } catch (e) {
        if (!host || (!(e instanceof ConnectionError) && !describe(e).includes('连不上主设备')))
          throw e
      }
    }
    const label = Array.from(request.label.replace(/[\p{Cc}\s]+/gu, ' ').trim())
      .slice(0, 80)
      .join('')
    await check('queue_interrupt', { request: { ...request, label } })
    notice('请求已保存在本机，重连后核实。')
  }
  function acknowledge(key: string) {
    void check('ack_interrupt', { key }).catch((e) => notice(describe(e)))
  }
  return {
    entries,
    interrupt,
    acknowledge,
    pendingStop: (id: string) => entries.some((it) => it.request.id === id && !it.receipt),
  }
}

export function InterruptNotice() {
  const { entries, acknowledge } = useSession()
  const first = entries.find((it) => it.receipt) || entries[0]
  if (!first) return null
  const n = entries.length
  return (
    <div className="interrupt-notice" role="status">
      <div>
        <small>
          {n > 1 ? n + ' 项 · ' : ''}
          {date(first.at)} · {first.request.label}
        </small>
        <div>
          {first.receipt ||
            (first.request.action.kind === 'pause'
              ? '暂停尚未确认，重连后核实。'
              : '停止尚未确认，重连后核实。')}
        </div>
      </div>
      {first.receipt && (
        <button className="quiet" onClick={() => acknowledge(first.key)} aria-label="已读回执">
          <Check />
        </button>
      )}
    </div>
  )
}
