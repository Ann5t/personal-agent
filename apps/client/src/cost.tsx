import { useState, useRef } from 'react'
import type { Budget, Progress } from './goal-state'
import type { Message } from './schema'

const unit = 1000000
const limit = unit * unit
const amount = (n?: number) => (n === undefined ? '' : String(n / unit))
export function money(value: string) {
  if (!/^\d{1,7}(?:[.,。]\d{0,6})?$/.test(value.trim())) return -1
  const n = Math.round(Number(value.trim().replace(/[，。 ,]/g, '.')) * unit)
  return n > limit ? -1 : n
}
export function formatted(value: number, b: Budget) {
  return (b.currency === 'CNY' ? '¥' : '$') + amount(value)
}
export function estimated(p: Progress) {
  const b = p.limits.budget
  return b ? b.call * p.used + b.search * p.sources : 0
}
export function affordable(p: Progress, calls: number, topup: number) {
  const left = p.limits.calls + calls - p.used
  const b = p.limits.budget
  if (!b) return left
  if (topup < 0 || b.total + topup > limit) return 0
  return Math.max(0, Math.min(left, Math.floor((b.total + topup - estimated(p)) / b.call)))
}
export function ModelUse({
  message,
  record,
}: {
  message?: Message
  record?: Pick<Message['details'], 'usage' | 'model_calls'>
}) {
  const d = message?.details || record
  const u = d?.usage
  if (!u?.reports) return null
  return (
    <details className="actions-trace">
      <summary>
        用量 · {(u.input + u.output).toLocaleString()} tokens
        {u.reports !== (d?.model_calls || 0) ? '（部分）' : ''}
      </summary>
      <p className="hint">
        输入 {u.input.toLocaleString()}{' '}
        {u.cached > 0 && '（其中缓存 ' + u.cached.toLocaleString() + '）'} · 输出{' '}
        {u.output.toLocaleString()}{' '}
        {u.reasoning > 0 && '（其中推理 ' + u.reasoning.toLocaleString() + '）'}
      </p>
      <p className="hint">
        {d?.model_calls} 次模型请求，收到 {u.reports} 份用量记录。
        {u.reports !== (d?.model_calls || 0) ? '未返回用量的请求未计入。' : ''}
      </p>
    </details>
  )
}
export function BudgetChoice({
  value,
  set,
  sources,
}: {
  value?: Budget
  set: (b?: Budget) => void
  sources: number
}) {
  const box = useRef<HTMLDetailsElement>(null)
  const [currency, change] = useState<Budget['currency']>(value?.currency || 'CNY')
  const [total, totalTo] = useState(amount(value?.total))
  const [call, callTo] = useState(amount(value?.call))
  const [search, searchTo] = useState(amount(value?.search))
  const next = {
    currency,
    total: money(total),
    call: money(call),
    search: !sources ? 0 : money(search),
  }
  const valid = next.call > 0 && next.search >= 0 && next.total >= next.call + sources * next.search
  const save = (v?: Budget) => {
    set(v)
    if (box.current) box.current.open = false
  }
  return (
    <details className="goal-money" ref={box}>
      <summary>预估预算{value ? ' · ' + formatted(value.total, value) : '（可选）'}</summary>
      <p className="hint">
        按你填写的单价预留，含分工、继续调用和补查。单次模型费用应包含模型联网。实际账单可能不同。
      </p>
      <label>
        币种
        <select value={currency} onChange={(e) => change(e.target.value as Budget['currency'])}>
          <option value="CNY">人民币</option>
          <option value="USD">美元</option>
        </select>
      </label>
      <label>
        总预算
        <input inputMode="decimal" value={total} onChange={(e) => totalTo(e.target.value)} />
      </label>
      <label>
        模型每次预留
        <input inputMode="decimal" value={call} onChange={(e) => callTo(e.target.value)} />
      </label>
      {sources > 0 && (
        <label>
          独立搜索每次
          <input inputMode="decimal" value={search} onChange={(e) => searchTo(e.target.value)} />
        </label>
      )}
      {!valid && (
        <small>
          至少预留一次模型调用{sources > 0 && '和 ' + sources + ' 次搜索费用'}，最多六位小数。
        </small>
      )}
      <div className="actions">
        {value && (
          <button type="button" className="quiet" onClick={() => save()}>
            移除预算
          </button>
        )}
        <button type="button" className="subtle" disabled={!valid} onClick={() => save(next)}>
          设定预算
        </button>
      </div>
    </details>
  )
}
