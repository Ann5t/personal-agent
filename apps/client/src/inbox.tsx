import { useEffect, useRef, useState } from 'react'
import {
  Archive,
  ChevronRight,
  Ellipsis,
  ExternalLink,
  FileText,
  Inbox as Tray,
  MessageCircle,
  Reply,
  Settings,
} from 'lucide-react'
import { api, describe } from './api'
import { date, newRequest, lookup, type Sent, type Space } from './schema'
import { Busy, Empty, Header, Icon, Problem, Row, useAction } from './primitives'
import { useSession } from './workspace'
import { isWeb, Markup } from './markup'

import { Preferences } from './inbox-settings'

export type Policy = {
  local: boolean
  web: boolean
  history: boolean
  discovery_source?: string
  discovery_history?: boolean
  topic_model?: { service: string; model: string }
  model_daily?: number
  offline_pdf: boolean
  offline_extra: boolean
  cache_mib: number
  offset_minutes: number
  daily: number
  quiet_start: number
  quiet_end: number
}
type Origin = { space: string; message: string; title: string }
type Entry = {
  brief?: {
    model: string
    links: { title: string; url: string; page_date?: string }[]
    failed: boolean
    checks: { name: string; error: string; count: number }[]
  }
  id: string
  created: number
  topic: string
  title: string
  summary: string
  url: string
  via: string
  from_chat?: boolean
  download_issue?: string
  downloading?: boolean
  files: { mime: string; id: string; name: string; size: number; url: string; digest: string }[]
  sources: Origin[]
  seen: boolean
  archived: boolean
  muted: boolean
  reply: string | null
}
export type Mailbox = {
  policy: Policy
  generation: number
  topics: number
  upcoming?: string[]
  model_calls?: number
  model_failed?: number
  calls: number
  failed: number
  last: number | null
  notices: Entry[]
  muted: string[]
  before: [number, string] | null
}

function useInbox(archived = false, focus?: string, active = true, before?: [number, string]) {
  const { info } = useSession()
  const [data, set] = useState<Mailbox>()
  const [error, report] = useState('')
  useEffect(() => {
    if (!active) return
    const signal = new AbortController()
    api<Mailbox>({ op: 'inbox', archived, focus, before }, signal.signal)
      .then((v) => {
        if (!signal.signal.aborted) {
          set(v)
          report('')
        }
      })
      .catch((e) => {
        if (!signal.signal.aborted) report(describe(e))
      })
    return () => signal.abort()
  }, [info.revision, archived, focus, active, before])
  return { data, error }
}

export function MemoryAccess({ item }: { item: Space }) {
  const { info, refresh } = useSession()
  const { busy, run, error } = useAction()
  const [confirm, ask] = useState(false)
  const excluded = info.inbox?.excluded || []
  const blocked = excluded.includes(item.id)
  if (item.parent && excluded.includes(item.parent))
    return <p className="hint">所属项目已排除，助手不会参考这条对话。</p>
  function apply() {
    void run(async () => {
      await api({ op: 'allow_inbox', space: item.id, allow: blocked })
      ask(false)
      await refresh()
    })
  }
  return (
    <>
      {!confirm ? (
        <Row tail={<ChevronRight />} disabled={busy} onClick={() => ask(true)}>
          {blocked ? '重新允许助手参考' : '从助手参考范围排除'}
        </Row>
      ) : (
        <div className="access-confirm">
          <p>
            {blocked
              ? '重新允许后，助手可以在已开启的范围内参考这里的讨论。'
              : '助手会移除由此产生的线索并停止跟进。原有对话和资料都保留。'}
            {item.kind === 'project' ? '这也会影响移入项目的对话。' : ''}
          </p>
          <div className="actions">
            <button className="quiet" onClick={() => ask(false)}>
              取消
            </button>
            <button className="primary" disabled={busy} onClick={apply}>
              {blocked ? '重新允许' : '排除'}
            </button>
          </div>
        </div>
      )}
      <Problem text={error} />
    </>
  )
}

function useSeen(item: Entry, visible: boolean) {
  const ref = useRef<HTMLElement>(null)
  useEffect(() => {
    const el = ref.current
    if (!el || !visible || item.seen) return
    let timer: ReturnType<typeof setTimeout> | undefined
    let inView = false,
      submitted = false
    function schedule() {
      clearTimeout(timer)
      if (!document.hidden && inView && !submitted)
        timer = setTimeout(() => {
          submitted = true
          void api({ op: 'notice', id: item.id, action: 'read' }).catch(() => {
            submitted = false
          })
        }, 900)
    }
    const observer = new IntersectionObserver(
      ([e]) => {
        inView =
          e.isIntersecting && (e.intersectionRatio >= 0.48 || e.intersectionRect.height >= 205)
        schedule()
      },
      { threshold: [0, 0.25, 0.48, 0.75, 1] },
    )
    observer.observe(el)
    document.addEventListener('visibilitychange', schedule)
    return () => {
      clearTimeout(timer)
      observer.disconnect()
      document.removeEventListener('visibilitychange', schedule)
    }
  }, [item.id, item.seen, visible])
  return ref
}

function Letter({
  item,
  visible,
  focus,
  replying,
  reply,
}: {
  item: Entry
  visible: boolean
  focus: boolean
  replying: boolean
  reply: (v: boolean) => void
}) {
  const { refresh, info, go, panel } = useSession()
  const [menu, more] = useState(false)
  const [text, edit] = useState('')
  const [request, identify] = useState(newRequest)
  const { run, busy, error } = useAction()
  const card = useSeen(item, visible)
  const area = useRef<HTMLTextAreaElement>(null)
  const { service, model } = lookup(info, info.defaults)
  const web = isWeb(item.url)
  const reminder = !web && (item.via === '定时提醒' || !!item.brief)
  useEffect(() => {
    if (focus && visible) card.current?.scrollIntoView({ block: 'nearest' })
  }, [focus, visible, card])
  useEffect(() => {
    if (!replying || !visible) return
    const el = area.current
    el?.focus()
    const fit = () => el?.closest('form')?.scrollIntoView({ block: 'nearest' })
    fit()
    window.addEventListener('resize', fit)
    return () => window.removeEventListener('resize', fit)
  }, [replying, visible])
  function act(action: string) {
    void run(async () => {
      await api({ op: 'notice', id: item.id, action })
      more(false)
      await refresh()
    })
  }
  function submit() {
    if (!text.trim() || !model || item.reply) return
    void run(async () => {
      const sent = await api<Sent>({
        op: 'send',
        input: {
          request,
          notice: item.id,
          text,
          choice: { ...info.defaults, web: 'off', sources: [] },
        },
      })
      go(sent.space)
    })
  }
  return (
    <article
      ref={card}
      data-notice={item.id}
      aria-label={item.title}
      className={'letter' + (item.seen ? '' : ' unseen')}
    >
      <div className="letter-top">
        <time>{date(item.created)}</time>
        <Icon label="消息选项" aria-expanded={menu} onClick={() => more(!menu)}>
          <Ellipsis />
        </Icon>
      </div>
      {menu && (
        <div className="letter-menu">
          <Row onClick={() => act(item.archived ? 'restore' : 'archive')} disabled={busy}>
            {item.archived ? '恢复消息' : '归档消息'}
          </Row>
          {reminder ? (
            <Row onClick={() => panel({ view: 'reminders' })}>管理提醒与简报</Row>
          ) : (
            <Row onClick={() => act(item.muted ? 'resume' : 'mute')} disabled={busy}>
              {item.muted ? '恢复跟进' : '不再跟进这个话题'}
            </Row>
          )}
          {web &&
            item.sources.map((o) => (
              <Row key={o.message} onClick={() => go(o.space, o.message)}>
                回到原讨论<small>{o.title}</small>
              </Row>
            ))}
        </div>
      )}
      <h3>{item.title}</h3>
      {item.brief ? (
        <>
          {item.brief.failed ? (
            <p className="error">{item.summary}</p>
          ) : (
            <Markup text={item.summary} />
          )}
          {item.brief.links
            .filter((c) => isWeb(c.url))
            .map((c, i) => (
              <a
                key={i}
                className="news-link"
                target="_blank"
                rel="noopener noreferrer"
                href={c.url}
              >
                {c.title || new URL(c.url).hostname} {c.page_date?.slice(0, 10)} <ExternalLink />
              </a>
            ))}
          {!!item.brief.model && <small className="news-check">{item.brief.model}</small>}
          {item.brief.checks
            .filter((c) => c.error)
            .map((c, i) => (
              <small className="news-check" key={i}>
                {c.name} · {c.error}
              </small>
            ))}
        </>
      ) : web ? (
        <>
          {item.summary && <p>{item.summary}</p>}
          <a className="news-link" target="_blank" rel="noopener noreferrer" href={item.url}>
            {new URL(item.url).hostname.replace(/^www\./, '')}
            <ExternalLink />
          </a>
          {item.files?.map((file) => (
            <button
              className="letter-file"
              key={file.id}
              onClick={() => panel({ view: 'noticeFile', notice: item.id, file })}
            >
              <FileText aria-hidden="true" />
              <span>{file.name}</span>
              <small>
                {file.size < 1048576
                  ? Math.max(1, Math.round(file.size / 1024)) + ' KB'
                  : (file.size / 1048576).toFixed(1) + ' MB'}
              </small>
            </button>
          ))}
          {item.downloading && !item.archived && !item.muted && (
            <small className="news-check" role="status">
              <Busy /> 正在检查公开附件…
            </small>
          )}
          {!item.downloading && item.download_issue && !item.archived && !item.muted && (
            <details className="inbox-schedule">
              <summary>附件未全部下载</summary>
              <p>{item.download_issue}</p>
              <button
                className="quiet"
                disabled={busy}
                onClick={() =>
                  run(async () => {
                    await api({ op: 'retry_notice', id: item.id })
                    await refresh()
                  })
                }
              >
                {busy ? <Busy /> : '重试下载'}
              </button>
            </details>
          )}
          <small className="news-check">{item.via} 检索摘要，详情以原文为准。</small>
        </>
      ) : (
        <div className="related-discussions">
          {reminder && <p>{item.summary}</p>}
          {item.sources.map((o) => (
            <Row tail={<ChevronRight />} key={o.message} onClick={() => go(o.space, o.message)}>
              {o.title}
            </Row>
          ))}
        </div>
      )}
      <div className="letter-why">
        <small>
          {reminder
            ? item.via
            : item.from_chat
              ? '你在「' +
                item.sources[0]?.title +
                '」里提过' +
                item.topic.split(' ').slice(0, -2).join(' ')
              : web
                ? '你查过“' + item.topic + '”'
                : '这两段对话提到了同一件事'}
        </small>
        {item.reply ? (
          <Icon label="打开回复对话" onClick={() => go(item.reply!)}>
            <MessageCircle />
          </Icon>
        ) : (
          !replying && (
            <Icon
              label="回复"
              onClick={() => {
                more(false)
                reply(true)
              }}
            >
              <Reply />
            </Icon>
          )
        )}
      </div>
      {replying && !item.reply && (
        <form
          className="note-reply"
          onSubmit={(e) => {
            e.preventDefault()
            submit()
          }}
        >
          <textarea
            aria-label="回复内容"
            rows={2}
            ref={area}
            value={text}
            readOnly={busy}
            maxLength={1800}
            onChange={(e) => {
              edit(e.target.value)
              identify(newRequest())
            }}
            placeholder="回复这条消息"
          />
          <small>
            {model
              ? (web ? '这条消息、原文链接和回复' : '共同话题和回复') +
                '会发给' +
                service?.name +
                '，在独立对话里继续。'
              : '先接入一个模型。'}
          </small>
          <div className="actions">
            <button type="button" disabled={busy} className="subtle" onClick={() => reply(false)}>
              取消
            </button>
            {model ? (
              <button type="submit" className="primary" disabled={!text.trim() || busy}>
                {busy ? <Busy /> : '发送'}
              </button>
            ) : (
              <button type="button" className="primary" onClick={() => panel({ view: 'connect' })}>
                接入模型
              </button>
            )}
          </div>
        </form>
      )}
      <Problem text={error} />
    </article>
  )
}

export function Inbox({
  focus,
  archived,
  visible,
  previous,
  before,
}: {
  focus?: string
  archived: boolean
  visible: boolean
  previous: boolean
  before?: [number, string]
}) {
  const { panel } = useSession()
  const { data, error } = useInbox(archived, focus, visible, before)
  const [draft, write] = useState('')
  const prefs = () => panel({ view: 'inboxSettings' })
  const recent = data && (data.policy.web || data.policy.local || !!data.policy.discovery_source)
  return (
    <>
      <Header
        title={archived ? '已归档的消息' : '助手'}
        previous={previous}
        actions={
          !archived && (
            <>
              <Icon label="已归档的消息" onClick={() => panel({ view: 'inbox', archived: true })}>
                <Archive />
              </Icon>
              <Icon label="助手设置" onClick={prefs}>
                <Settings />
              </Icon>
            </>
          )
        }
      />
      <div className="panel-scroll letters">
        <Problem text={error} />
        {!data && !error && <Busy />}
        {data && !data.notices.length && (
          <Empty
            icon={<Tray />}
            title={archived ? '暂无归档消息' : recent ? '还没有新线索' : '有新线索时，在这里看'}
          >
            {!archived && (
              <>
                <p>
                  {recent
                    ? data.policy.discovery_source && !data.topics
                      ? '聊到想参加的比赛或关注的产品时，助手会留意相关消息。'
                      : data.policy.web && !data.topics
                        ? '试着用多源搜索查一次公开信息。'
                        : '有新的出处或相关讨论时会出现在这里。'
                    : data.policy.discovery_source !== undefined
                      ? '聊过的比赛开始报名、关注的产品有了优惠，助手可以帮你留意。'
                      : '可以在本机找出相关讨论，也可以跟进你查过的公开信息。'}
                </p>
                <button className="subtle" onClick={prefs}>
                  {recent ? '查看助手设置' : '选择要开启的帮助'}
                </button>
              </>
            )}
          </Empty>
        )}
        {data?.notices.map((item) => (
          <Letter
            key={item.id}
            item={item}
            focus={focus === item.id}
            visible={visible}
            replying={draft === item.id}
            reply={(open) => write(open ? item.id : '')}
          />
        ))}
        {data?.before && (
          <Row
            tail={<ChevronRight />}
            onClick={() => panel({ view: 'inbox', archived, before: data.before! })}
          >
            更早的消息
          </Row>
        )}
      </div>
    </>
  )
}

export function InboxSettings({ previous }: { previous: boolean }) {
  const { data, error } = useInbox()
  if (!data)
    return (
      <>
        <Header title="助手设置" previous={previous} />
        <div className="panel-scroll">
          <Problem text={error} />
          {!error && <Busy />}
        </div>
      </>
    )
  return <Preferences key={data.generation} data={data} previous={previous} />
}
