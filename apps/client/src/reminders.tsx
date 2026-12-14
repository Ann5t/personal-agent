import { useEffect, useState } from 'react'
import { AlarmClock, ChevronRight, Plus } from 'lucide-react'
import { api, describe } from './api'
import { newRequest, type Message } from './schema'
import type { Control } from './goal-state'
import { useBrief } from './brief'
import { useSession } from './workspace'
import { Busy, Header, Icon, Problem, Row, useAction } from './primitives'
import {
  datetime,
  display,
  localTime,
  repeats,
  suggestReminder,
  wantsBrief,
  zone,
  type Repeat,
  type Reminder,
} from './reminder-time'
import './reminders.css'

export function ReminderAction({ message }: { message: Message }) {
  const { space, panel } = useSession()
  if (!space || space.archived || message.phase !== 'complete' || message.details.local_note)
    return null
  return (
    <Row icon={<AlarmClock />} onClick={() => panel({ view: 'reminder', message })}>
      提醒我
    </Row>
  )
}

export function Reminders({ previous }: { previous: boolean }) {
  const { panel, info } = useSession()
  const [list, set] = useState<Reminder[]>()
  const [problem, report] = useState('')
  useEffect(() => {
    const controller = new AbortController()
    void api<Reminder[]>({ op: 'reminders' }, controller.signal)
      .then((items) => {
        if (!controller.signal.aborted) {
          set(items)
          report('')
        }
      })
      .catch((e) => {
        if (!controller.signal.aborted) report(describe(e))
      })
    return () => controller.abort()
  }, [info.revision])
  const row = (item: Reminder) => {
    const scope = info.spaces.find((s) => s.id === item.space)
    const status = item.running ? '整理中' : item.paused ? '已暂停' : item.done ? '已送达' : ''
    return (
      <Row
        key={item.id}
        className="reminder-row"
        onClick={() => panel({ view: 'reminder', item })}
        tail={<ChevronRight />}
      >
        {item.timing.title}
        <small>
          {item.timing.brief && '简报 · '}
          {status && status + ' · '}
          {display(item.timing)}
        </small>
        {scope && <small>{scope.title}</small>}
      </Row>
    )
  }
  return (
    <>
      <Header
        title="提醒与简报"
        previous={previous}
        actions={
          list?.length ? (
            <Icon label="添加提醒" onClick={() => panel({ view: 'reminder' })}>
              <Plus />
            </Icon>
          ) : undefined
        }
      />
      <div className="panel-scroll">
        <Problem text={problem} />
        {!list && !problem && <Busy />}
        {list?.filter((i) => !i.done).map(row)}
        {list && list.some((i) => i.done) && (
          <details className="reminder-past">
            <summary>已送达</summary>
            {list.filter((i) => i.done).map(row)}
          </details>
        )}
        {list && !list.length && (
          <div className="reminder-empty">
            <AlarmClock size={32} />
            <p>可以直接说“明早八点提醒我看实验结果”，或从消息选项设置。</p>
            <button className="subtle" onClick={() => panel({ view: 'reminder' })}>
              添加提醒
            </button>
          </div>
        )}
        {list && list.some((i) => i.paused) && (
          <p className="hint">已暂停的提醒可点开重新设定时间。</p>
        )}
      </div>
    </>
  )
}

type Plan = {
  item?: Reminder
  message?: Message
  control?: Control
  instead?: () => void
  previous: boolean
}
export function ReminderView({ item, message, control, instead, previous }: Plan) {
  const { info, refresh, notice, close, back, space, consume, go, offline } = useSession()
  const [request] = useState(newRequest)
  const [initial] = useState(() => {
    if (item) return item.timing
    const timing = suggestReminder(control?.text || '')
    if (!control) timing.title = message?.body.trim().split('\n')[0]?.slice(0, 120) || ''
    return timing
  })
  const [title, edit] = useState(initial.title)
  const [time, select] = useState(localTime(initial.due, initial.offset_minutes))
  const [repeat, choose] = useState<Repeat>(initial.repeat)
  const [removing, ask] = useState(false)
  const { run, busy, error } = useAction()
  const offset = initial.offset_minutes
  const due = datetime(time, offset)
  const { on, brief, toggle, options } = useBrief(item, wantsBrief(control?.text || ''), title)
  const enabled = (!on || !!brief) && !!title.trim() && !!time && due > Date.now()
  const scope = item?.space || message?.space || (control ? space?.id : undefined)
  const origin = scope && info.spaces.find((s) => s.id === scope)?.title
  const change = (action: 'edit' | 'pause' | 'remove') =>
    run(async () => {
      const timing = { title, due, offset_minutes: offset, repeat, brief }
      const command = item
        ? {
            action,
            id: item.id,
            revision: item.revision,
            timing: action === 'edit' ? timing : undefined,
          }
        : { action: 'add', request, space: scope, anchor: message?.id, timing }
      const result = await api<Reminder | null>({ op: 'reminder', change: command })
      if (control) consume(control)
      if (item) back()
      else if (!message && result) go(result.space, result.anchor)
      else close()
      notice(
        action === 'pause'
          ? '已暂停这条提醒'
          : action === 'remove'
            ? '已移除提醒'
            : on
              ? '已设置定时简报'
              : '已设置提醒',
      )
      await refresh()
    })
  return (
    <>
      <Header title={on ? '定时简报' : item ? '调整提醒' : '设置提醒'} previous={previous} />
      <div className="panel-scroll stack reminder-editor">
        {toggle}
        <label>
          {on ? '简报要求' : '提醒内容'}
          <textarea
            aria-label={on ? '简报要求' : '提醒内容'}
            value={title}
            maxLength={280}
            rows={3}
            placeholder={on ? '例如，汇总今日的人工智能资讯' : '例如，查看实验结果'}
            onChange={(e) => edit(e.target.value.replace(/[\r\n]+/g, ' '))}
          />
        </label>
        <label>
          提醒时间
          <input
            aria-label="提醒时间"
            type="datetime-local"
            value={time}
            onChange={(e) => select(e.target.value)}
          />
        </label>
        <label>
          重复
          <select
            aria-label="重复"
            value={repeat}
            onChange={(e) => choose(e.target.value as Repeat)}
          >
            {Object.entries(repeats).map(([value, name]) => (
              <option key={value} value={value}>
                {name}
              </option>
            ))}
          </select>
        </label>
        {options}
        <p className="hint">
          {zone(offset)} · {origin || '新对话'}。由{info.linked?.name || '本机'}保存，到时发到助手。
          {repeat === 'monthly' ? '短月在月末提醒。' : ''}离线后会补发一次，手机通知可能延迟。
        </p>
        {!time && <p className="hint">请填写有效的提醒时间。</p>}
        {time && due <= Date.now() && <p className="hint">请选一个将来的时间。</p>}
        {item && (
          <>
            <Row onClick={() => go(item.space, item.anchor)}>回到原消息</Row>
            {!item.done && !item.paused && (
              <Row disabled={busy || offline} onClick={() => change('pause')}>
                暂停提醒
              </Row>
            )}
            {removing ? (
              <div className="actions">
                <button className="quiet" onClick={() => ask(false)}>
                  取消
                </button>
                <button
                  className="subtle"
                  disabled={busy || offline}
                  onClick={() => change('remove')}
                >
                  确认移除
                </button>
              </div>
            ) : (
              <Row className="danger" onClick={() => ask(true)}>
                移除提醒
              </Row>
            )}
          </>
        )}
        {instead && (
          <button className="quiet" onClick={instead}>
            作为普通消息发送
          </button>
        )}
        <Problem text={error} />
      </div>
      {!removing && (
        <footer className="panel-foot">
          <button
            className="primary"
            disabled={busy || offline || !enabled}
            onClick={() => change('edit')}
          >
            {busy ? (
              <Busy />
            ) : on ? (
              '确认定时简报'
            ) : item?.paused ? (
              '恢复提醒'
            ) : item ? (
              '保存并启用'
            ) : (
              '确认提醒'
            )}
          </button>
        </footer>
      )}
    </>
  )
}
