import type { ReactNode } from 'react'
import { BudgetChoice } from './cost'
import { useSession } from './workspace'
import type { Limits } from './goal-state'
import { lookup, type Service, type Choice } from './schema'

const jobs = [
  ['code', '写代码'],
  ['research', '整理资料'],
  ['check', '独立复核'],
] as const
export function TeamDefaults({
  service,
  value,
  choose,
}: {
  service: Service
  value: Choice
  choose: (value: Choice) => void
}) {
  if (!value.team && service.models.length < 2) return null
  return (
    <details className="message-team goal-settings rule">
      <summary>
        后台分工<span className="hint">{value.team ? '按用途选择' : '沿用当前模型'}</span>
      </summary>
      <p className="hint">仅在需要分工时，使用{service.name}的以下模型。聊天时临时指定优先。</p>
      {jobs.map(([kind, label]) => {
        const preferred = value.team?.[kind]
        const missing = !!preferred && !service.models.some((m) => m.id === preferred)
        return (
          <label className="goal-worker" key={kind}>
            {label}
            <select
              value={preferred || ''}
              onChange={(e) => {
                const next = { ...value.team }
                if (e.target.value) next[kind] = e.target.value
                else delete next[kind]
                choose({ ...value, team: Object.keys(next).length ? next : undefined })
              }}
            >
              {missing && (
                <option disabled value={preferred}>
                  原模型已移除
                </option>
              )}
              <option value="">沿用当前模型</option>
              {service.models.map((m) => (
                <option key={m.id} value={m.id}>
                  {m.name || m.id}
                </option>
              ))}
            </select>
          </label>
        )
      })}
    </details>
  )
}

export function GoalChoice({ children }: { children: ReactNode }) {
  const { draft, update, info, choice } = useSession()
  const value = draft.goal
  const { service, model } = lookup(info, choice)
  const groups = info.services
    .map((s) => ({
      name: s.name,
      models: s.models
        .filter((m) => choice.team || s.id !== service?.id || m.id !== model?.id)
        .map((m) => ({
          label: m.name || m.id,
          service: s.id,
          model: m.id,
          key: s.id === service?.id ? m.id : JSON.stringify([s.id, m.id]),
        })),
    }))
    .filter((g) => g.models.length)
  const all = groups.flatMap((g) => g.models)
  const selected = all.find(
    (x) => x.service === draft.worker?.service && x.model === draft.worker?.model,
  )
  const valid = !draft.worker || !!selected
  const external = !!draft.worker && draft.worker.service !== service?.id
  const adjust = (limits: Limits | null) =>
    update({ goal: limits, solo: undefined, ...(!limits ? { worker: undefined } : {}) })
  const workerList = (
    <label className="goal-worker">
      {value ? '分工时用' : '分工模型'}
      <select
        value={valid ? selected?.key || '' : '#unavailable'}
        onChange={(e) => {
          const target = all.find((item) => item.key === e.target.value)
          update({
            worker: target ? { service: target.service, model: target.model } : undefined,
          })
        }}
      >
        {!valid && (
          <option disabled value="#unavailable">
            原模型已不可用
          </option>
        )}
        <option value="">{choice.team ? '按用途选择' : '当前模型'}</option>
        {groups.map((g) => (
          <optgroup key={g.models[0].service} label={g.name}>
            {g.models.map((m) => (
              <option key={m.key} value={m.key}>
                {m.label}
              </option>
            ))}
          </optgroup>
        ))}
      </select>
    </label>
  )

  return (
    <section className="goal-settings rule">
      <label>
        持续推进
        <input
          type="checkbox"
          checked={!!value}
          onChange={(e) => adjust(e.target.checked ? { calls: 6, minutes: 15 } : null)}
        />
      </label>
      {!value && (
        <details className="message-team">
          <summary>
            技能与分工
            <span className="hint">
              {draft.solo
                ? '单独回答'
                : draft.worker
                  ? selected?.label || '需重新选择'
                  : choice.team
                    ? '按用途选择'
                    : '自动分工'}
            </span>
          </summary>
          {children}
          <label>
            允许分头核对
            <input
              type="checkbox"
              checked={!draft.solo}
              onChange={(e) =>
                update({ solo: e.target.checked ? undefined : true, worker: undefined })
              }
            />
          </label>
          {!draft.solo && (
            <>
              {(all.length > 0 || draft.worker) && workerList}
              <p className="hint">
                {external
                  ? '只有需要分工时才发给另一家，发送前确认共享范围。'
                  : '简单问题直接答。复杂问题可额外调用模型，最多并行核对三项。'}
              </p>
            </>
          )}
        </details>
      )}
      {value && (
        <>
          <div className="goal-caps">
            <label>
              最多调用模型
              <select
                aria-label="最多调用模型"
                value={value.calls}
                onChange={(e) => adjust({ ...value, calls: Number(e.target.value) })}
              >
                {[3, 6, 10, 16, 30, 60, 100, 200].map((x) => (
                  <option key={x} value={x}>
                    {x} 次
                  </option>
                ))}
              </select>
            </label>
            <label>
              限时
              <select
                aria-label="持续推进限时"
                value={value.minutes}
                onChange={(e) => adjust({ ...value, minutes: Number(e.target.value) })}
              >
                {[5, 15, 30, 60, 120, 240, 480, 720, 1440].map((x) => (
                  <option key={x} value={x}>
                    {x < 60 ? x + ' 分钟' : x / 60 + ' 小时'}
                  </option>
                ))}
              </select>
            </label>
          </div>
          {model?.persistent && (
            <>
              <label>
                优先使用原生持续推理
                <input
                  type="checkbox"
                  checked={!value.fixed_effort}
                  onChange={(e) => adjust({ ...value, fixed_effort: !e.target.checked })}
                />
              </label>
              <p className="hint">
                {value.fixed_effort
                  ? '按所选思考强度分步推进。'
                  : '启用时由模型调节思考强度，可能增加用量。服务明确不支持时，按额度改用分步推进。'}
              </p>
            </>
          )}
          {(all.length > 0 || draft.worker) && workerList}
          {children}
          <BudgetChoice
            value={value.budget}
            sources={choice.web === 'multiple' ? choice.sources.length : 0}
            set={(budget) => adjust({ ...value, budget })}
          />
          <p className="hint">
            {external
              ? '发送前确认分工服务和可见内容。两家服务共用调用上限。'
              : draft.worker
                ? '需要分头核对时，所选模型也会收到本次上下文。共用调用上限，只对本条生效。'
                : '仅本条生效。所选模型可分头处理，提前完成就停。搜索另计，实际费用由服务商决定。'}
          </p>
        </>
      )}
    </section>
  )
}
