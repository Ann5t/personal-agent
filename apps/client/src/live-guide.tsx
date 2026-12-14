import { useState } from 'react'
import { useSession } from './workspace'
import { BackStep } from './primitives'
import type { Choice } from './schema'
import type { Command, ScreenState } from './use-live'

function label(op: Command): string {
  switch (op.action) {
    case 'click':
      return '单击 (' + op.x + ', ' + op.y + ')'
    case 'scroll':
      return (
        (op.dy > 0 ? '下滚' : '上滚') + Math.abs(op.dy) + ' 像素，位置 (' + op.x + ', ' + op.y + ')'
      )
    case 'key':
      return '按键 ' + op.key
    case 'type':
      return '输入「' + op.text + '」'
    default:
      return '无法识别'
  }
}

export function LivePlan({
  plan,
  decide,
  busy,
}: {
  plan: NonNullable<ScreenState['plan']>
  busy: boolean
  decide: (yes: boolean) => void
}) {
  return (
    <section className="live-plan stack">
      {plan.working ? (
        <div className="live-bar">
          <span role="status">正在查看这张画面…</span>
          <button disabled={busy} className="quiet" onClick={() => decide(false)}>
            取消建议
          </button>
        </div>
      ) : (
        <>
          {plan.action && <h3 className="live-action">{label(plan.action)}</h3>}
          <p>{plan.reason}</p>
          {!plan.matches && <p className="hint">当前画面有变化。建议仅供参考，可接管核对。</p>}
          {plan.matches && plan.action && (
            <p className="hint">只执行这一步。操作会影响当前窗口和已登录的账号。</p>
          )}
          <div className="live-bar">
            <button className="subtle" disabled={busy} onClick={() => decide(false)}>
              {plan.action ? '拒绝' : '收起'}
            </button>
            {plan.action && (
              <button
                className="primary"
                disabled={busy || !plan.matches}
                onClick={() => decide(true)}
              >
                允许一次
              </button>
            )}
          </div>
        </>
      )}
    </section>
  )
}

export function AskScreen({
  image,
  send,
  cancel,
  busy,
}: {
  image?: string
  send: (ask: { choice: Choice; endpoint: string; task: string }) => void
  cancel: () => void
  busy: boolean
}) {
  const { choice, info, panel } = useSession()
  const options = info.services.flatMap((service) =>
    service.models
      .filter((model) => model.images)
      .map((model) => ({ service, model, key: JSON.stringify([service.id, model.id]) })),
  )
  const [saved, select] = useState(
    () =>
      options.find((x) => x.service.id === choice.service && x.model.id === choice.model)?.key ||
      options[0]?.key,
  )
  const selected = options.find((x) => x.key === saved)
  const [task, edit] = useState('')
  return (
    <div className="live-plan stack">
      <BackStep onBack={cancel} />
      {options.length === 0 ? (
        <>
          <p>需要能看图的模型。</p>
          <button className="subtle" onClick={() => panel({ view: 'settings', tab: 'models' })}>
            设置模型
          </button>
        </>
      ) : (
        <>
          <label>
            发给
            <select value={selected?.key || ''} onChange={(e) => select(e.target.value)}>
              {!selected && (
                <option value="" disabled>
                  重新选择
                </option>
              )}
              {options.map((o) => (
                <option key={o.key} value={o.key}>
                  {o.service.name} · {o.model.name}
                </option>
              ))}
            </select>
          </label>
          {selected && <p className="hint">{selected.service.endpoint}</p>}
          {image && (
            <img
              className="live-thumb"
              src={'data:image/jpeg;base64,' + image}
              alt="即将分享的画面"
            />
          )}
          <textarea
            value={task}
            maxLength={2000}
            aria-label="对画面的要求"
            rows={2}
            placeholder="描述问题，或请助手建议下一步"
            onChange={(e) => edit(e.target.value)}
          />
          <p className="hint">
            发送当前整张画面和这段要求一次。请避开敏感信息。每步操作都要你同意。
          </p>
        </>
      )}
      <div className="live-bar">
        <button className="subtle" onClick={cancel}>
          取消
        </button>
        {selected && (
          <button
            className="primary"
            disabled={busy || !task.trim()}
            onClick={() => {
              const { service, model } = selected
              const effort = model.effort.includes(choice.effort)
                ? choice.effort
                : model.effort[0] || ''
              send({
                task: task.trim(),
                endpoint: service.endpoint,
                choice: { service: service.id, model: model.id, effort, sources: [], web: 'off' },
              })
            }}
          >
            发送这一帧
          </button>
        )}
      </div>
    </div>
  )
}
