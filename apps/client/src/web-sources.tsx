import { useState } from 'react'
import { ChevronRight, ChevronLeft, Globe, Plus, Trash2, X } from 'lucide-react'
import { api } from './api'
import { BackStep, Busy, Header, Icon, Problem, Row, useAction } from './primitives'
import { canConfigure, modeLabels, type Api, type Choice, type Service } from './schema'
import { useSession } from './workspace'

const providers = [
  { api: 'deepseek_search', name: 'DeepSeek', endpoint: 'https://api.deepseek.com' },
  { api: 'brave', name: 'Brave Search', endpoint: 'https://api.search.brave.com/res/v1' },
  { api: 'duckduckgo', name: 'DuckDuckGo', endpoint: '' },
  { api: 'tavily', name: 'Tavily', endpoint: 'https://api.tavily.com' },
  { api: 'perplexity', name: 'Perplexity', endpoint: 'https://api.perplexity.ai' },
  { api: 'exa', name: 'Exa', endpoint: 'https://api.exa.ai' },
  { api: 'bocha', name: '博查', endpoint: 'https://api.bochaai.com/v1' },
  { api: 'you_com', name: 'You.com', endpoint: 'https://ydc-index.io/v1' },
  { api: 'firecrawl', name: 'Firecrawl', endpoint: 'https://api.firecrawl.dev/v2' },
  { api: 'searxng', name: 'SearXNG', endpoint: '' },
  { api: 'custom_search', name: '自定义接入', endpoint: '' },
] as const
const original = new Set(['deepseek_search', 'brave', 'tavily', 'searxng'])
export const deepseekSource = (s: Service) =>
  s.api === 'deepseek_search' &&
  ['https://api.deepseek.com', 'https://api.deepseek.com/v1'].includes(s.endpoint)
export const searchable = (s: Service) =>
  s.api === 'deepseek' || providers.some((p) => p.api === s.api)

export function WebSettings() {
  const { info, panel } = useSession()
  const services = info.services.filter(searchable)
  return (
    <>
      <section>
        <h4>独立搜索</h4>
        {services.map((s) =>
          !canConfigure(info) ? (
            <p key={s.id}>{s.name}</p>
          ) : (
            <Row
              key={s.id}
              icon={<Globe />}
              tail={<ChevronRight />}
              onClick={() =>
                panel(
                  s.api === 'deepseek'
                    ? { view: 'connect', service: s }
                    : { view: 'webSource', service: s },
                )
              }
            >
              {s.name}
              <small>
                {s.api === 'deepseek'
                  ? '与模型共用密钥'
                  : deepseekSource(s)
                    ? '已可用于接入模型'
                    : new URL(s.endpoint).hostname}
              </small>
            </Row>
          ),
        )}
        {canConfigure(info) && (
          <Row icon={<Plus />} onClick={() => panel({ view: 'webSource' })}>
            接入搜索来源
          </Row>
        )}
      </section>
      <p className="hint">
        {info.linked &&
          (canConfigure(info)
            ? '正在管理“' + info.linked.name + '”上的搜索来源。'
            : '请在主服务或管理设备上更改搜索设置。')}
        点输入框旁的模型名，选择联网范围。助手自动查新可在助手设置中单独开启。
      </p>
    </>
  )
}

export function WebSource({
  service,
  previous,
  inside,
}: {
  service?: Service
  previous: boolean
  inside?: (added?: Service) => void
}) {
  const { info, popPanel, refresh, notice, showPicker } = useSession()
  const [kind, pick] = useState<Api>(
    service?.api || (info.services.some((s) => s.api === 'deepseek') ? 'brave' : 'deepseek_search'),
  )
  const template = providers.find((t) => t.api === kind)!
  const [format, selectFormat] = useState<Api>('custom_search')
  const actual = kind === 'custom_search' && !service ? format : kind
  const fromInstance = actual === 'searxng' || actual === 'duckduckgo'
  const [address, changeAddress] = useState(service?.endpoint || '')
  const [secret, changeSecret] = useState('')
  const [label, name] = useState(service?.name || '')
  const [confirm, remove] = useState(false)
  const { busy, error, run, setError } = useAction()
  const custom =
    kind === 'searxng' ||
    kind === 'duckduckgo' ||
    kind === 'custom_search' ||
    (!!service && service.endpoint !== template.endpoint)
  const same =
    !service &&
    !custom &&
    info.services.find(
      (s) =>
        (s.api === kind || (kind === 'deepseek_search' && s.api === 'deepseek')) &&
        s.endpoint.replace(/\/v1$/, '') === template.endpoint.replace(/\/v1$/, ''),
    )
  function save() {
    void run(async () => {
      const endpoint =
        service?.endpoint ||
        (custom
          ? fromInstance
            ? address.trim().replace(/\/search\/?$/, '')
            : address.trim()
          : template.endpoint)
      if (!endpoint) throw Error('请填写服务地址。')
      if (!custom && !secret.trim() && !service?.has_key) throw Error('请粘贴搜索服务的 API 密钥。')
      const display =
        label.trim() ||
        (actual === 'duckduckgo'
          ? 'DuckDuckGo'
          : custom
            ? new URL(endpoint).hostname
            : template.name)
      const input = {
        service: { id: service?.id || '', name: display, endpoint, api: actual, models: [] },
        key: service && !secret ? null : secret.trim(),
      }
      const saved = await api<Service>({ op: 'configure', input })
      await refresh()
      if (inside) inside(saved)
      else popPanel()
    })
  }
  return (
    <>
      {inside ? (
        <header className="panel-head">
          <Icon label="返回" data-menu-cancel onClick={() => inside()}>
            <ChevronLeft />
          </Icon>
          <h2>接入搜索来源</h2>
          <Icon label="关闭" onClick={() => showPicker(null)}>
            <X />
          </Icon>
        </header>
      ) : (
        <Header title={service ? '管理搜索来源' : '接入搜索来源'} previous={previous} />
      )}
      <div className="panel-scroll form-pane">
        {info.linked && (
          <p className="hint">
            搜索设置和密钥将发送到“{info.linked.name}”并保存在那里，所有已连接的设备都能使用。
          </p>
        )}
        {!service ? (
          <label>
            搜索服务
            <select
              aria-label="搜索服务"
              value={kind}
              disabled={busy}
              onChange={(e) => {
                pick(e.target.value as Api)
                selectFormat('custom_search')
                changeSecret('')
                const instances = info.services.filter((s) => s.api === 'searxng')
                changeAddress(
                  e.target.value === 'duckduckgo' && instances.length === 1
                    ? instances[0].endpoint
                    : '',
                )
                name('')
                setError('')
              }}
            >
              {providers
                .filter((p) => info.extended_search || original.has(p.api))
                .map((p) => (
                  <option key={p.api} value={p.api}>
                    {p.name}
                  </option>
                ))}
            </select>
          </label>
        ) : (
          <p>{template.name}</p>
        )}
        {same ? (
          <>
            <p>已经接入 {same.name}。在模型选择里点“多源搜索”即可使用。</p>
            {inside && (
              <button className="primary" onClick={() => inside(same)}>
                使用已有来源
              </button>
            )}
          </>
        ) : (
          <>
            {kind === 'deepseek_search' && !custom && info.extended_search && (
              <p className="hint">与 DeepSeek 模型共用密钥。接入后在模型设置里选择要用的模型。</p>
            )}
            {kind === 'custom_search' && !service && (
              <label>
                兼容格式
                <select
                  value={format}
                  onChange={(e) => {
                    selectFormat(e.target.value as Api)
                    changeSecret('')
                    changeAddress('')
                  }}
                >
                  <option value="custom_search">通用 JSON（POST）</option>
                  {providers
                    .filter((p) => p.api !== 'custom_search')
                    .map((p) => (
                      <option value={p.api} key={p.api}>
                        {p.name}
                      </option>
                    ))}
                </select>
              </label>
            )}
            {(service || custom) && (
              <label>
                显示名称
                <input
                  placeholder={actual === 'duckduckgo' ? 'DuckDuckGo' : '留空使用站点名称'}
                  value={label}
                  onChange={(e) => name(e.target.value)}
                />
              </label>
            )}
            {custom && !service && (
              <label>
                {actual === 'duckduckgo' ? 'SearXNG 实例地址' : '服务地址'}
                <input
                  type="url"
                  autoCapitalize="none"
                  spellCheck={false}
                  autoComplete="off"
                  value={address}
                  onChange={(e) => changeAddress(e.target.value)}
                  placeholder={
                    actual === 'custom_search'
                      ? 'https://search.example.org/api/search'
                      : 'https://search.example.org'
                  }
                />
                <small>
                  {actual === 'duckduckgo'
                    ? '通过 SearXNG 只查 DuckDuckGo。实例需启用 DuckDuckGo 和 JSON 输出。'
                    : actual === 'searxng'
                      ? '实例需要允许 JSON 格式的结果。'
                      : actual === 'custom_search'
                        ? '填写完整接口地址。发送 query、max_results，读取 results 中的 title、url 和 snippet。密钥按 Bearer 发送。'
                        : '填写兼容服务的基础地址。只给受信任的地址提供该服务专用的密钥。'}
                </small>
              </label>
            )}
            <label>
              {actual === 'duckduckgo' ? '实例密钥（可选）' : 'API 密钥'}
              <input
                type="password"
                autoComplete="off"
                autoCapitalize="none"
                readOnly={busy}
                aria-label="搜索 API 密钥"
                placeholder={
                  service?.has_key
                    ? '留空保留原密钥'
                    : custom
                      ? '无需密钥时可留空'
                      : '粘贴服务商提供的密钥'
                }
                value={secret}
                onChange={(e) => changeSecret(e.target.value)}
              />
              {(!custom || service) && <small>{service?.endpoint || template.endpoint}</small>}
            </label>
            {service &&
              (confirm ? (
                <div className="stack">
                  <BackStep onBack={() => remove(false)} />
                  <p>移除后保留过去的回答。原来选了这个来源的项目需要重新选择联网范围。</p>
                  <div className="actions">
                    <button className="quiet" onClick={() => remove(false)}>
                      取消
                    </button>
                    <button
                      className="danger"
                      disabled={busy}
                      onClick={() =>
                        run(async () => {
                          await api({ op: 'remove_service', id: service.id })
                          await refresh()
                          popPanel()
                          notice('已移除搜索来源')
                        })
                      }
                    >
                      确认移除
                    </button>
                  </div>
                </div>
              ) : (
                <Row icon={<Trash2 />} onClick={() => remove(true)}>
                  移除来源
                </Row>
              ))}
            <Problem text={error} />
          </>
        )}
      </div>
      {!confirm && !same && (
        <footer className="panel-foot">
          <button className="primary" disabled={busy} onClick={save}>
            {busy ? <Busy /> : '保存'}
          </button>
        </footer>
      )}
    </>
  )
}

export function WebChoice({
  value,
  choose,
  native,
  add,
  compact = false,
}: {
  value: Choice
  choose: (value: Choice) => void
  native: boolean
  add: () => void
  compact?: boolean
}) {
  const { info, notice } = useSession()
  const sources = info.services.filter((s) => searchable(s) && (!native || s.id !== value.service))
  const selected = sources.filter((s) => value.sources.includes(s.id)).map((s) => s.id)
  const unlisted = selected.length !== value.sources.length
  function move(web: Choice['web']) {
    if (web === 'multiple' && !sources.length) {
      if (!canConfigure(info)) {
        notice('请先在主服务或管理设备上接入独立搜索来源。')
        return
      }
      add()
      return
    }
    choose({
      ...value,
      web,
      sources:
        web === 'multiple'
          ? selected.length
            ? selected
            : sources.slice(0, 6).map((s) => s.id)
          : [],
    })
  }
  function toggle(id: string) {
    if (selected.includes(id)) {
      const next = selected.filter((x) => x !== id)
      if (!next.length) move('off')
      else choose({ ...value, sources: next })
    } else if (selected.length < 6) choose({ ...value, sources: [...selected, id] })
    else notice('一次最多选六家。')
  }
  return (
    <section className="rule stack web-choice">
      <span>联网搜索</span>
      <div className="segments web-segments">
        {(['off', 'model', 'multiple'] as const).map((web) => (
          <button
            key={web}
            aria-pressed={value.web === web}
            disabled={web === 'model' && !native}
            onClick={() => move(web)}
          >
            {modeLabels[web]}
          </button>
        ))}
      </div>
      {!native && value.web !== 'multiple' && (
        <small>
          {value.model ? '这个模型没有自带搜索，可选多源搜索。' : '选定模型后可用它自带的搜索。'}
        </small>
      )}
      {value.web === 'multiple' && compact && (
        <small>已选 {selected.length} 个来源，选定模型后可调整。</small>
      )}
      {value.web === 'multiple' && !compact && (
        <div className="web-options">
          <small>{native ? '模型联网和以下来源' : '独立搜索来源'}</small>
          {unlisted && (
            <p role="alert" className="hint">
              有来源已移除。请重新选择联网范围。
            </p>
          )}
          {sources.map((s) => (
            <label key={s.id} className="check">
              <input
                type="checkbox"
                checked={selected.includes(s.id)}
                onChange={() => toggle(s.id)}
              />
              <span>{s.name}</span>
            </label>
          ))}
          {canConfigure(info) && (
            <Row
              icon={<Plus />}
              onClick={() => {
                add()
              }}
            >
              接入搜索来源
            </Row>
          )}
        </div>
      )}
    </section>
  )
}
