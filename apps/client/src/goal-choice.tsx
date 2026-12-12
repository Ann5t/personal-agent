import { useSession } from './workspace'
import type { Limits } from './goal-state'

export function GoalChoice() {
  const { draft, update, info } = useSession()
  const value = draft.goal
  if (!info.continuous && !value) return null
  const adjust = (limits: Limits | null) => update({ goal: limits })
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
          <p className="hint">
            {info.continuous
              ? '仅本条生效。所选模型可分头处理，提前完成就停。搜索另计，实际费用由服务商决定。'
              : '主服务尚未支持。请先关闭此选项或升级主服务。'}
          </p>
        </>
      )}
    </section>
  )
}
