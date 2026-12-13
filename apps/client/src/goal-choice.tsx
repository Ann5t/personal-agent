import { useSession } from './workspace'
import type { Limits } from './goal-state'
import { lookup } from './schema'

export function GoalChoice() {
  const { draft, update, info, choice } = useSession()
  const value = draft.goal
  if (!info.continuous && !value) return null
  const { service, model } = lookup(info, choice)
  const options = service?.models.filter((m) => m.id !== model?.id) || []
  const valid =
    !draft.worker ||
    (service?.id === draft.worker.service && !!options.find((x) => x.id === draft.worker?.model))
  const adjust = (limits: Limits | null) =>
    update({ goal: limits, ...(!limits ? { worker: undefined } : {}) })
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
                {[3, 6, 10, 16].map((x) => (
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
                {[5, 15, 30, 60].map((x) => (
                  <option key={x} value={x}>
                    {x} 分钟
                  </option>
                ))}
              </select>
            </label>
          </div>
          {((info.worker_models && options.length > 0) || draft.worker) && (
            <label className="goal-worker">
              分工时用
              <select
                value={valid ? draft.worker?.model || '' : '#unavailable'}
                onChange={(e) =>
                  update({
                    worker:
                      service && e.target.value
                        ? { service: service.id, model: e.target.value }
                        : undefined,
                  })
                }
              >
                {!valid && (
                  <option disabled value="#unavailable">
                    原模型已不可用
                  </option>
                )}
                <option value="">当前模型</option>
                {info.worker_models &&
                  options.map((m) => (
                    <option key={m.id} value={m.id}>
                      {m.name || m.id}
                    </option>
                  ))}
              </select>
            </label>
          )}
          <p className="hint">
            {draft.worker && info.worker_models
              ? '需要分头核对时，所选模型也会收到本次上下文。共用调用上限，只对本条生效。'
              : info.continuous
                ? '仅本条生效。所选模型可分头处理，提前完成就停。搜索另计，实际费用由服务商决定。'
                : '主服务尚未支持。请先关闭此选项或升级主服务。'}
          </p>
        </>
      )}
    </section>
  )
}
