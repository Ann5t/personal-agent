import { useState } from 'react'
import { useSession } from './workspace'
import { searchable } from './web-sources'
import { searchTerms } from './search-terms'
import type { Service } from './schema'
import type { Reminder } from './reminder-time'

export type Brief = {
  service: Service
  model: string
  native: boolean
  sources: Service[]
  terms: string
}
export function useBrief(item: Reminder | undefined, suggested: boolean, title: string) {
  const { info, base, panel } = useSession()
  const saved = item?.timing.brief
  const [on, switchOn] = useState(!!saved || suggested)
  const controls = info.services.flatMap((service) =>
    service.models.map((model) => ({
      service,
      model,
      key: JSON.stringify([service.id, model.id]),
    })),
  )
  const preferred = saved
    ? JSON.stringify([saved.service.id, saved.model])
    : JSON.stringify([base.service || info.defaults.service, base.model || info.defaults.model])
  const [key, pick] = useState(preferred)
  const current = controls.find((x) => x.key === key)
  const [native, setNative] = useState(
    saved?.native ??
      (suggested &&
        base.web !== 'off' &&
        !!current?.model.native_search &&
        !base.sources.includes(current.service.id)),
  )
  const search = info.services.filter(searchable)
  const [chosen, select] = useState<string[]>(() =>
    saved
      ? saved.sources.map((s) => s.id)
      : suggested && base.web === 'multiple'
        ? base.sources
        : [],
  )
  const [custom, edit] = useState<string | undefined>(saved?.terms || undefined)
  const terms = custom ?? searchTerms(title)
  const sources = search.filter((s) => chosen.includes(s.id))
  const needsWeb =
    /(?:今天|今日|昨日|昨天|最新|实时|本周|本日|today|latest).{0,36}(?:资讯|新闻|动态|热点|公告|报道|要闻|快讯|简报|头条|热搜|news|headlines)|^(?:搜一下|搜索|上网查|联网查|检索)/i.test(
      title.trim(),
    )
  const valid =
    current &&
    (!needsWeb || native || !!sources.length) &&
    (!native || current.model.native_search) &&
    sources.length === chosen.length &&
    (!chosen.length || !!terms.trim())
  const brief: Brief | undefined =
    on && valid && current
      ? {
          service: current.service,
          model: current.model.id,
          native,
          sources,
          terms: sources.length ? terms.trim() : '',
        }
      : undefined
  const toggle = (
    <div className="brief-mode" role="group" aria-label="到时做什么">
      <button type="button" aria-pressed={!on} onClick={() => switchOn(false)}>
        只提醒
      </button>
      <button type="button" aria-pressed={on} onClick={() => switchOn(true)}>
        定时简报
      </button>
    </div>
  )
  const options = on && (
    <>
      {!controls.length ? (
        <p>请先到设置接入模型，或改为只提醒。</p>
      ) : (
        <label>
          简报模型
          <select
            value={key}
            onChange={(e) => {
              pick(e.target.value)
              setNative(false)
            }}
          >
            {!current && (
              <option disabled value={key}>
                请重新选择模型
              </option>
            )}
            {controls.map(({ key, model, service }) => (
              <option key={key} value={key}>
                {service.name} · {model.name || model.id}
              </option>
            ))}
          </select>
        </label>
      )}
      {current && (
        <>
          {(current.model.native_search || !!search.length || native || chosen.length > 0) && (
            <details
              className="brief-sources"
              open={native || chosen.length > 0 || suggested || undefined}
            >
              <summary>
                联网来源
                <span>
                  {native || chosen.length
                    ? '已选 ' + (chosen.length + Number(native)) + ' 个'
                    : '不联网'}
                </span>
              </summary>
              {(current.model.native_search || native) && (
                <label>
                  <input
                    type="checkbox"
                    checked={native}
                    onChange={(e) => {
                      setNative(e.target.checked)
                      if (e.target.checked) select(chosen.filter((id) => id !== current.service.id))
                    }}
                  />
                  {current.model.native_search ? '模型联网' : '原模型联网不可用，请取消'}
                </label>
              )}
              {search
                .filter((s) => !native || s.id !== current.service.id)
                .map((s) => (
                  <label key={s.id}>
                    <input
                      type="checkbox"
                      checked={chosen.includes(s.id)}
                      disabled={chosen.length >= 6 && !chosen.includes(s.id)}
                      onChange={(e) =>
                        select(
                          e.target.checked ? [...chosen, s.id] : chosen.filter((id) => id !== s.id),
                        )
                      }
                    />
                    {s.name}
                  </label>
                ))}
              {sources.length !== chosen.length && (
                <button
                  type="button"
                  className="quiet"
                  onClick={() => select(sources.map((s) => s.id))}
                >
                  移除已失效的来源
                </button>
              )}
            </details>
          )}
          {!!chosen.length && (
            <label>
              公开检索词
              <input
                maxLength={120}
                value={terms}
                onChange={(e) => edit(e.target.value)}
                placeholder="只填可公开查询的内容"
              />
            </label>
          )}
          {needsWeb && !native && !chosen.length && (
            <div>
              <p className="hint">这份简报需要最新资料，请先选择联网来源。</p>
              {!search.length && !current.model.native_search && (
                <button
                  type="button"
                  className="subtle"
                  onClick={() => panel({ view: 'webSource' })}
                >
                  接入搜索来源
                </button>
              )}
            </div>
          )}
          <p className="hint">
            每次向{current.service.name}发出以上要求，最多调用一次模型。
            {sources.length ? '每家独立来源只收检索词，各查一次，结果交给模型。' : ''}
            {native ? '模型还可以自行搜索。' : ''}可能产生费用。不读取历史、项目文件或操作设备。
          </p>
        </>
      )}
    </>
  )
  return { on, brief, toggle, options }
}
