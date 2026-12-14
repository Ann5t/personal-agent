import { CornerDownLeft, FileText } from 'lucide-react'
import { useSession } from './workspace'
import { active, date, intensity, modeLabels, type Message } from './schema'
import { Header, Problem, Row, useAction } from './primitives'
import { Evidence } from './evidence'
import { ModelUse } from './cost'

export function hasEvidence(m: Message) {
  const d = m.details
  return !!(
    d.citations.length ||
    d.checks?.length ||
    d.native_search ||
    d.activity?.length ||
    d.reviews?.length ||
    d.recalled?.length ||
    d.memories?.length
  )
}

export function AnswerDetail({ message, previous }: { message: Message; previous: boolean }) {
  const { thread, panel, notice, go } = useSession()
  const m = thread?.messages.find((t) => t.id === message.id) || message
  const { run, error } = useAction()
  const { choice } = m.details
  const available = (id: string) => thread?.files.some((f) => f.id === id)
  const citations = m.details.citations
    .filter((c) => c.id && !c.url)
    .flatMap((c) =>
      c.page_images?.length
        ? c.page_images.map((page) => ({
            ...c,
            page,
            excerpt: c.page === page ? c.excerpt : undefined,
          }))
        : [c],
    )
  return (
    <>
      <Header title={hasEvidence(m) ? '回答依据' : '回答详情'} previous={previous} />
      <div className="panel-scroll stack">
        {citations.length > 0 && (
          <section>
            {citations.map((c, i) =>
              c.id ? (
                <Row
                  key={i}
                  icon={<FileText />}
                  disabled={!available(c.id)}
                  onClick={() =>
                    panel({
                      view: 'file',
                      id: c.id,
                      version: c.version,
                      page: c.page,
                      second: c.second,
                    })
                  }
                >
                  {c.title}
                  <small>
                    第 {c.version} 版{c.page ? ' · 第 ' + c.page + ' 页' : ''}
                    {!available(c.id)
                      ? ' · 原件不可用'
                      : c.second !== undefined
                        ? ' · ' + c.second + ' 秒'
                        : c.page_images?.length
                          ? ' · 原页图'
                          : c.excerpt
                            ? ' · 资料节选'
                            : ''}
                  </small>
                  {c.excerpt && <span className="source-excerpt">{c.excerpt}</span>}
                </Row>
              ) : null,
            )}
          </section>
        )}
        <Evidence message={m} />
        <ModelUse message={m} />
        {m.details.skill && (
          <p className="hint">
            已交给模型的技能 · {m.details.skill.name} · 第 {m.details.skill.revision} 版
          </p>
        )}
        {!!m.details.activity?.length && (
          <details className="actions-trace">
            <summary>工作记录 · {m.details.activity.length} 步</summary>
            <ol>
              {m.details.activity.map((item, i) => (
                <li key={i} className={item.label && !item.success ? 'error' : undefined}>
                  {item.check ? (
                    <details className="execution-check">
                      <summary>{item.label}</summary>
                      <div className="hint">{item.check.runtime}</div>
                      {!!item.check.inputs.length && (
                        <div>只读副本 · {item.check.inputs.join('、')}</div>
                      )}
                      <pre>
                        <code>{item.check.code}</code>
                      </pre>
                      <button
                        className="quiet"
                        onClick={() =>
                          run(async () => {
                            await navigator.clipboard.writeText(item.check!.code)
                            notice('已复制验证步骤')
                          })
                        }
                      >
                        {item.check.runtime.includes('离线浏览器')
                          ? '复制操作步骤'
                          : '复制验证代码'}
                      </button>
                      {item.check.output && <pre>{item.check.output}</pre>}
                      {!!item.check.created.length && (
                        <div>生成 · {item.check.created.join('、')}</div>
                      )}
                    </details>
                  ) : (
                    item.label || (active(m) ? item.action : '未完成')
                  )}
                </li>
              ))}
            </ol>
            {!!m.details.model_calls && (
              <span className="hint">本次调用模型 {m.details.model_calls} 次</span>
            )}
          </details>
        )}
        {!!m.details.reviews?.length && (
          <details className="actions-trace">
            <summary>分工记录 · {m.details.reviews.length} 项</summary>
            <ol>
              {m.details.reviews.map((job, i) => (
                <li key={i}>
                  <strong>{job.title}</strong>
                  <div className="hint">
                    {job.service} · {job.model} {job.calls > 0 && '· ' + job.calls + ' 次'}
                  </div>
                  <p className={job.failed ? 'error' : undefined}>
                    {job.result || (active(m) ? '等待核对结果' : '未收到结果')}
                  </p>
                </li>
              ))}
            </ol>
          </details>
        )}
        {!!m.details.memories?.length && (
          <details className="actions-trace">
            <summary>参考的记忆 · {m.details.memories.length} 条</summary>
            {m.details.memories.map((key, i) => (
              <Row key={key.message} onClick={() => go(m.space, key.message)}>
                查看第 {i + 1} 条原消息<small>回答时使用第 {key.revision} 版</small>
              </Row>
            ))}
          </details>
        )}
        {!!m.details.recalled?.length && (
          <details className="actions-trace">
            <summary>回看对话 · {m.details.recalled.length} 条</summary>
            {m.details.recalled.map((r) => (
              <Row key={r.message} icon={<CornerDownLeft />} onClick={() => go(m.space, r.message)}>
                {r.excerpt}
                <small>
                  {r.role === 'user' ? '我' : '助手'} · {date(r.created)}
                </small>
              </Row>
            ))}
          </details>
        )}
        <Problem text={error} />
        <section className="hint">
          <p>
            {m.details.service_name} · {choice.model}
            {choice.effort ? ' · ' + intensity[choice.effort] : ''}
          </p>
          <p>
            {modeLabels[choice.web]} · {date(m.created)}
          </p>
        </section>
      </div>
    </>
  )
}
