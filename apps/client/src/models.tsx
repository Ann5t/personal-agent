import { TransferLink } from './backup'
import { Installation } from './installation'
import { GoalChoice } from './goal-choice'
import { ChatGPT, Usage, legacyOpenAI } from './chatgpt'
import { useState } from 'react'
import { WebSource, WebSettings, WebChoice, deepseekSource } from './web-sources'
import { Devices } from './devices'
import {
  Check,
  ChevronDown,
  ChevronRight,
  Globe,
  Plus,
  Server,
  SlidersHorizontal,
  Trash2,
  ArrowLeft,
} from 'lucide-react'
import { api } from './api'
import {
  intensity,
  modeLabels,
  canConfigure,
  lookup,
  preset,
  type Api,
  type Choice,
  type Model,
  type Service,
} from './schema'
import { useSession, type Picker } from './workspace'
import {
  BackStep,
  Busy,
  Header,
  Icon,
  Problem,
  Row,
  SearchField,
  Sheet,
  useAction,
} from './primitives'

const entries = [
  { key: 'deepseek', name: 'DeepSeek', url: 'https://api.deepseek.com', api: 'deepseek' },
  { key: 'plan', name: 'ChatGPT', url: 'https://api.openai.com/v1', api: 'chatgpt' },
  { key: 'custom', name: '其他服务', url: '', api: 'chat' },
] as const
const blankModel = (id: string): Model => ({
  id,
  name: id,
  effort: [],
  native_search: false,
  images: false,
})
const findEntry = (s?: Service) =>
  s
    ? deepseekSource(s)
      ? entries[0]
      : entries.find((t) => t.api === s.api && s.endpoint === t.url) || entries[2]
    : entries[0]

export function Connect({ service, previous }: { service?: Service; previous: boolean }) {
  const { popPanel, info, refresh, notice } = useSession()
  const [entry, setEntry] = useState<(typeof entries)[number]>(findEntry(service))
  const [name, setName] = useState(service?.name || entry.name)
  const [endpoint, setEndpoint] = useState<string>(service?.endpoint || entry.url)
  const [protocol, setProtocol] = useState<Api>(
    service && deepseekSource(service) ? 'deepseek' : service?.api || entry.api,
  )
  const [secret, setSecret] = useState('')
  const [models, setModels] = useState<Model[]>(service?.models || [])
  const [catalog, setCatalog] = useState<Model[]>([])
  const [manual, setManual] = useState(false)
  const [query, setQuery] = useState('')
  const [custom, setCustom] = useState('')
  const [confirm, ask] = useState(false)
  const { busy, error, setError, run } = useAction()
  const shared =
    entry.key === 'deepseek' && info.extended_search
      ? service
        ? deepseekSource(service)
          ? service
          : undefined
        : info.services.find(deepseekSource)
      : undefined
  const existing = shared || service
  const input = {
    service: {
      id: existing?.id || '',
      name: name.trim(),
      api: protocol,
      endpoint: shared?.endpoint || endpoint,
      models,
    },
    key: existing && !secret ? null : secret.trim(),
  }
  const builtin = entry.key !== 'custom'
  function choose(e: typeof entry) {
    if (entry === e) return
    setEntry(e)
    setProtocol(e.api)
    setEndpoint(e.url)
    setName(e.key === 'custom' ? '' : e.name)
    setSecret('')
    setCatalog([])
    setModels([])
    setError('')
    setQuery('')
    setCustom('')
    setManual(false)
  }
  function discover() {
    void run(async () => {
      if (!endpoint.trim()) throw new Error('请先填写服务地址。')
      if (builtin && !secret.trim() && !existing?.has_key) throw new Error('请先粘贴 API 密钥。')
      const result = await api<Model[]>({ op: 'discover', input })
      setCatalog(result)
      setQuery('')
      setManual(false)
      if (result.length === 1 && !models.length) setModels(result)
    })
  }
  const selected = models.map((m) => m.id)
  function toggle(m: Model) {
    setModels((prev) =>
      prev.some((v) => v.id === m.id) ? prev.filter((v) => v.id !== m.id) : [...prev, m],
    )
  }
  function save() {
    void run(async () => {
      if (!endpoint.trim()) throw new Error('请填写服务地址。')
      if (builtin && !secret.trim() && !existing?.has_key) throw new Error('请先粘贴 API 密钥。')
      const list =
        manual && custom.trim() && !selected.includes(custom.trim())
          ? [...models, blankModel(custom.trim())]
          : models
      if (!list.length) throw new Error('请选择至少一个模型。')
      const display = name.trim() || new URL(endpoint).hostname
      const saved = await api<Service>({
        op: 'configure',
        input: { ...input, service: { ...input.service, name: display, models: list } },
      })
      await refresh()
      popPanel()
      notice(
        !info.defaults.service
          ? '已设 ' + saved.models[0].name + ' 为默认模型'
          : '已保存 ' + saved.name,
      )
    })
  }
  const filtered = catalog.filter((m) =>
    (m.id + ' ' + m.name).toLowerCase().includes(query.trim().toLowerCase()),
  )
  const plan = entry.key === 'plan' || (!!service && legacyOpenAI(service))
  const blocked = !plan && !builtin && legacyOpenAI({ api: protocol, endpoint })
  return (
    <>
      <Header title={service ? '管理模型服务' : '接入模型'} previous={previous} />
      <div className="panel-scroll form-pane">
        {info.linked && !plan && (
          <p className="hint">
            模型设置和密钥将发送到“{info.linked.name}”并保存在那里，所有已连接的设备都能使用。
          </p>
        )}
        {!service && (
          <div className="segments" aria-label="模型来源">
            {entries.map((e) => (
              <button
                key={e.key}
                disabled={busy}
                aria-pressed={entry === e}
                onClick={() => choose(e)}
              >
                {e.name}
              </button>
            ))}
          </div>
        )}
        {plan ? (
          <ChatGPT service={service} />
        ) : (
          <>
            {(!builtin || !!service) && (
              <label>
                服务名称
                <input
                  value={name}
                  onChange={(e) => setName(e.target.value)}
                  placeholder="例如，家里的模型"
                />
              </label>
            )}
            {!builtin && !service && (
              <>
                <label>
                  接口类型
                  <select
                    value={protocol}
                    onChange={(e) => {
                      setProtocol(e.target.value as Api)
                      setModels([])
                      setCatalog([])
                    }}
                  >
                    <option value="chat">Chat Completions 兼容</option>
                    <option value="responses">Responses 兼容</option>
                  </select>
                </label>
                <label>
                  服务地址
                  <input
                    value={endpoint}
                    onChange={(e) => {
                      setEndpoint(e.target.value)
                      setCatalog([])
                    }}
                    type="url"
                    inputMode="url"
                    placeholder="https://example.com/v1"
                    autoCapitalize="none"
                    autoComplete="off"
                    spellCheck={false}
                  />
                </label>
              </>
            )}
            {blocked ? (
              <p role="alert" className="hint">
                OpenAI 请在上方选择 ChatGPT 登录。
              </p>
            ) : (
              <label>
                API 密钥
                <input
                  type="password"
                  aria-label="API 密钥"
                  value={secret}
                  readOnly={busy}
                  onChange={(e) => {
                    setSecret(e.target.value)
                    setCatalog([])
                  }}
                  placeholder={
                    existing?.has_key
                      ? shared
                        ? '已沿用搜索密钥'
                        : '留空保留原密钥'
                      : builtin
                        ? '粘贴服务商提供的密钥'
                        : '无需密钥时可留空'
                  }
                  autoComplete="off"
                  autoCapitalize="none"
                  spellCheck={false}
                />
                {(builtin || !!service) && <small>{shared?.endpoint || endpoint}</small>}
                {entry.key === 'deepseek' && (
                  <small>
                    {shared
                      ? '已接入搜索，直接读取模型列表即可。更换密钥会同时更新搜索。'
                      : '与 DeepSeek 搜索共用密钥。'}
                  </small>
                )}
              </label>
            )}
            {!blocked && !catalog.length && (
              <div className="actions">
                <button
                  className={models.length || manual ? 'quiet' : 'primary'}
                  onClick={discover}
                  disabled={busy}
                >
                  {busy ? <Busy /> : '读取模型列表'}
                </button>
                {!manual && (
                  <button
                    className="quiet"
                    onClick={() => {
                      setManual(true)
                      setError('')
                    }}
                  >
                    添加模型 ID
                  </button>
                )}
              </div>
            )}
            {catalog.length > 0 && (
              <section className="catalog">
                <div className="section-top">
                  <h3>选择模型</h3>
                  <button className="quiet" onClick={() => setManual(!manual)}>
                    {manual ? '收起模型 ID' : '添加模型 ID'}
                  </button>
                </div>
                {catalog.length > 5 && (
                  <SearchField value={query} onChange={setQuery} label="搜索模型" />
                )}
                <div className="options">
                  {filtered.slice(0, 100).map((m) => (
                    <Row
                      key={m.id}
                      aria-pressed={selected.includes(m.id)}
                      onClick={() => toggle(m)}
                      tail={selected.includes(m.id) ? <Check /> : undefined}
                    >
                      {m.name}
                    </Row>
                  ))}
                  {!filtered.length && <p className="hint">未找到，可以添加完整的模型 ID。</p>}
                  {filtered.length > 100 && <p className="hint">输入名称可查找其余模型。</p>}
                </div>
              </section>
            )}
            {manual && (
              <label>
                模型 ID
                <div className="inline-input">
                  <input
                    value={custom}
                    onChange={(e) => setCustom(e.target.value)}
                    placeholder="服务商提供的完整标识"
                    autoCapitalize="none"
                    autoComplete="off"
                    spellCheck={false}
                  />
                  <Icon
                    label="添加模型"
                    disabled={!custom.trim() || selected.includes(custom.trim())}
                    onClick={() => {
                      toggle(blankModel(custom.trim()))
                      setCustom('')
                    }}
                  >
                    <Plus />
                  </Icon>
                </div>
                <small>适用于无法读取列表的服务。首次发消息时验证。</small>
              </label>
            )}
            {models.length > 0 && (
              <div className="stack">
                <h3>已选模型</h3>
                {models.map((m) => (
                  <ModelFields
                    key={m.id}
                    model={m}
                    protocol={protocol}
                    remove={() => toggle(m)}
                    set={(updated) =>
                      setModels((prev) =>
                        prev.map((other) => (other.id === m.id ? updated : other)),
                      )
                    }
                  />
                ))}
              </div>
            )}
            {service && !shared && (
              <div className="remove">
                {confirm ? (
                  <>
                    <BackStep onBack={() => ask(false)} />
                    <p>
                      {service.api === 'deepseek' ? '模型和搜索会一并移除。' : ''}
                      删除后会移除保存的密钥。原有对话和文件仍然保留。
                    </p>
                    <div className="actions">
                      <button className="quiet" onClick={() => ask(false)}>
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
                            notice('已移除服务')
                          })
                        }
                      >
                        确认移除
                      </button>
                    </div>
                  </>
                ) : (
                  <button className="quiet danger" onClick={() => ask(true)}>
                    <Trash2 />
                    移除服务
                  </button>
                )}
              </div>
            )}
            <Problem text={error} />
          </>
        )}
      </div>
      {!blocked && !plan && (!!models.length || !!catalog.length || manual) && (
        <footer className="panel-foot">
          <button
            className="primary"
            disabled={busy || !(models.length || (manual && custom.trim()))}
            onClick={save}
          >
            保存{models.length > 1 ? ' ' + models.length + ' 个模型' : ''}
          </button>
        </footer>
      )}
    </>
  )
}

function ModelFields({
  model,
  protocol,
  set,
  remove,
}: {
  model: Model
  protocol: Api
  set: (m: Model) => void
  remove: () => void
}) {
  const [expanded, expand] = useState(false)
  const levels =
    protocol === 'deepseek'
      ? ['none', 'low', 'high', 'max']
      : ['none', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max']
  return (
    <div className="capabilities">
      <div className="row-group">
        <Row
          icon={<SlidersHorizontal />}
          aria-expanded={expanded}
          onClick={() => expand(!expanded)}
        >
          {model.name}
        </Row>
        <Icon label={'移除 ' + model.name} onClick={remove}>
          <Trash2 />
        </Icon>
      </div>
      {expanded && (
        <div className="fields">
          <small>{model.id}</small>
          <label className="check">
            <input
              type="checkbox"
              checked={model.images}
              onChange={(e) => set({ ...model, images: e.target.checked })}
            />
            可读取图片
          </label>
          {(protocol === 'responses' || protocol === 'deepseek') && (
            <label className="check">
              <input
                type="checkbox"
                checked={model.native_search}
                onChange={(e) => set({ ...model, native_search: e.target.checked })}
              />
              支持内置联网搜索
            </label>
          )}
          <span>接口支持的思考强度</span>
          <div className="tags">
            {levels.map((level) => (
              <button
                type="button"
                key={level}
                aria-pressed={model.effort.includes(level)}
                onClick={() =>
                  set({
                    ...model,
                    effort: levels.filter((s) =>
                      s === level ? !model.effort.includes(s) : model.effort.includes(s),
                    ),
                  })
                }
              >
                {intensity[level]}
              </button>
            ))}
          </div>
        </div>
      )}
    </div>
  )
}

export function ModelPicker({
  which,
  imagesOnly = false,
}: {
  which: Exclude<Picker, 'photo'>
  imagesOnly?: boolean
}) {
  const { info, choice, base, update, showPicker, panel, edit, refresh, notice, space } =
    useSession()
  const [value, setValue] = useState(
    which === 'default' ? info.defaults : which === 'message' ? choice : base,
  )
  const { service, model } = lookup(info, value)
  const [list, setList] = useState(imagesOnly || !model)
  const [addSource, showSource] = useState(false)
  const [query, setQuery] = useState('')
  const { run, busy, error } = useAction()
  const close = () => showPicker(null)
  const levels = model?.effort.length ? ['', ...model.effort] : []
  const changingService = which === 'space' && !!base.service && base.service !== value.service
  const title =
    which === 'message'
      ? '本条消息'
      : which === 'default'
        ? '新对话和项目的默认选择'
        : space?.kind === 'project'
          ? '项目默认'
          : '对话默认'
  const choose = (next: Choice) => {
    setValue(next)
    if (which === 'message')
      update({
        choice: JSON.stringify(next) === JSON.stringify(base) ? null : next,
        ...(next.model !== value.model || next.service !== value.service
          ? { worker: undefined }
          : {}),
      })
  }
  function switchModel(s: Service, m: Model) {
    const next = preset(s, m)
    // Keep an explicit search selection when switching models. Never replace
    // an unavailable search with an unrelated provider.
    if (value.web === 'model') {
      if (m.native_search) next.web = 'model'
      else notice('此模型没有自带搜索，已切为不联网。可选多源搜索。')
    } else if (value.web === 'multiple') {
      next.sources = value.sources.filter((id) => !(id === s.id && m.native_search))
      if (next.sources.length) next.web = 'multiple'
      else if (m.native_search && value.sources.includes(s.id)) next.web = 'model'
    }
    choose(next)
  }
  const internet = (
    <WebChoice
      add={() => showSource(true)}
      value={value}
      choose={choose}
      native={!!model?.native_search}
      compact={list}
    />
  )
  if (addSource)
    return (
      <Sheet area="popup" close={() => showSource(false)}>
        <WebSource
          previous
          inside={(s) => {
            if (s) {
              const keep = value.sources.filter((id) => info.services.some((row) => row.id === id))
              if (keep.includes(s.id)) choose({ ...value, web: 'multiple', sources: keep })
              else if (keep.length < 6)
                choose({ ...value, web: 'multiple', sources: [...keep, s.id] })
              else notice('已保存。一次最多选六家，请先取消一个来源。')
            }
            showSource(false)
          }}
        />
      </Sheet>
    )
  return (
    <Sheet area="popup" close={() => (list && model && !imagesOnly ? setList(false) : close())}>
      <header className="panel-head">
        {list && model && !imagesOnly && (
          <Icon label="返回" data-menu-cancel onClick={() => setList(false)}>
            <ArrowLeft />
          </Icon>
        )}
        <h2>{list ? (imagesOnly ? '能看图的模型' : '模型与联网') : title}</h2>
        <Icon label="关闭选择" onClick={close}>
          <span className="cross">×</span>
        </Icon>
      </header>
      <div className="panel-scroll stack picker-content" key={list ? 'list' : 'current'}>
        {list ? (
          <>
            {!imagesOnly && internet}
            {info.services.reduce((n, s) => n + s.models.length, 0) > 6 && (
              <SearchField label="搜索模型或服务" value={query} onChange={setQuery} />
            )}
            {info.services.map((s) => {
              const options = s.models.filter(
                (m) =>
                  (!imagesOnly || m.images) &&
                  (m.name + ' ' + m.id + ' ' + s.name)
                    .toLowerCase()
                    .includes(query.trim().toLowerCase()),
              )
              if (!options.length) return null
              return (
                <section key={s.id}>
                  <h4>{s.name}</h4>
                  {options.map((m) => {
                    const same = service?.id === s.id && m.id === value.model
                    return (
                      <Row
                        key={m.id}
                        onClick={() => {
                          if (!same) switchModel(s, m)
                          if (imagesOnly) close()
                          else setList(false)
                        }}
                        aria-pressed={same}
                        tail={same ? <Check /> : undefined}
                      >
                        {m.name}
                      </Row>
                    )
                  })}
                </section>
              )
            })}
            {canConfigure(info) && (
              <Row
                icon={<Plus />}
                onClick={() => {
                  close()
                  panel({ view: 'connect' })
                }}
              >
                接入模型
              </Row>
            )}
            {!canConfigure(info) && !info.services.some((s) => s.models.length) && (
              <p className="hint">请先在主服务或已获管理权限的设备上接入模型。</p>
            )}
          </>
        ) : (
          <>
            <Row
              className="model-name"
              tail={
                <>
                  <span>{service?.name}</span>
                  <ChevronDown />
                </>
              }
              onClick={() => setList(true)}
            >
              {model?.name}
            </Row>
            {internet}
            {levels.length > 0 && (
              <section className="rule">
                <div className="section-top">
                  <span>思考强度</span>
                  <span>{intensity[value.effort] || '模型默认'}</span>
                </div>
                {levels.length > 1 && (
                  <input
                    aria-label="思考强度"
                    type="range"
                    min="0"
                    max={levels.length - 1}
                    aria-valuetext={intensity[value.effort] || '模型默认'}
                    value={Math.max(0, levels.indexOf(value.effort))}
                    onChange={(e) => choose({ ...value, effort: levels[Number(e.target.value)] })}
                  />
                )}
                <div className="levels">
                  {levels.map(
                    (e, i) =>
                      (levels.length <= 6 || i === 0 || i === levels.length - 1) && (
                        <button
                          key={e}
                          aria-pressed={e === value.effort}
                          onClick={() => choose({ ...value, effort: e })}
                        >
                          {intensity[e] || e || '默认'}
                        </button>
                      ),
                  )}
                </div>
              </section>
            )}
            {service?.api === 'chatgpt' && <Usage />}
            {which === 'message' && <GoalChoice />}
            {changingService && (
              <p className="hint" role="note">
                保存后，新消息、近期对话、附件和相关资料节选将发给 {service?.name}（
                {service?.endpoint}）。保存本身不会发送内容。
              </p>
            )}
            {which === 'message' && JSON.stringify(base) !== JSON.stringify(value) && (
              <button
                className="quiet"
                onClick={() => {
                  update({ choice: null, worker: undefined })
                  close()
                }}
              >
                恢复默认选择
              </button>
            )}
            <Problem text={error} />
          </>
        )}
      </div>
      {!list && which !== 'message' && (
        <footer className="panel-foot">
          <button
            className="primary"
            disabled={busy}
            onClick={() =>
              run(async () => {
                if (which === 'space') await edit('defaults', { choice: value })
                else {
                  await api({ op: 'defaults', choice: value })
                  await refresh()
                }
                notice('已更新默认选择')
                close()
              })
            }
          >
            {changingService ? '确认更换服务' : '保存'}
          </button>
        </footer>
      )}
    </Sheet>
  )
}

export function ModelButton() {
  const { choice, info, showPicker, ready, draft } = useSession()
  const { model, service } = lookup(info, choice)
  return (
    <button
      type="button"
      aria-label="选择本条消息的模型和联网"
      disabled={!ready}
      className="compact-model"
      onClick={() => showPicker('message')}
    >
      <span>
        {draft.goal ? '持续推进 · ' : ''}
        {service?.api === 'chatgpt' ? 'ChatGPT · ' : ''}
        {model?.name || (choice.model ? '切换模型' : '选择模型')}
        {choice.effort ? ' · ' + (intensity[choice.effort] || choice.effort) : ''}
      </span>
      <strong className={'net-label ' + (choice.web === 'off' ? '' : 'enabled')}>
        <Globe />
        {modeLabels[choice.web]}
      </strong>
      <ChevronDown />
    </button>
  )
}

export function Settings({
  previous,
  initial,
}: {
  previous: boolean
  initial?: 'models' | 'web' | 'devices' | 'about'
}) {
  const { info, showPicker, panel } = useSession()
  type Tab = 'models' | 'about' | 'devices' | 'web'
  const [tabs, select] = useState<Tab[]>([initial ?? (canConfigure(info) ? 'models' : 'devices')])
  const tab = tabs[tabs.length - 1]
  const setTab = (next: Tab) => {
    if (tab === next) return
    select((prev) =>
      matchMedia('(max-width:899px)').matches ? [...prev.slice(-10), next] : [next],
    )
  }
  const [loc, setLoc] = useState('')
  const { model, service } = lookup(info, info.defaults)
  const { run, error } = useAction()
  return (
    <>
      <Header title="设置" previous={previous} />
      {tabs.length > 1 && <BackStep onBack={() => select((prev) => prev.slice(0, -1))} />}
      <div className="settings-body">
        <nav className="settings-nav">
          <button aria-pressed={tab === 'models'} onClick={() => setTab('models')}>
            模型
          </button>
          <button aria-pressed={tab === 'web'} onClick={() => setTab('web')}>
            搜索
          </button>
          <button aria-pressed={tab === 'devices'} onClick={() => setTab('devices')}>
            我的设备
          </button>
          <button aria-pressed={tab === 'about'} onClick={() => setTab('about')}>
            本机与版本
          </button>
        </nav>
        <div key={tab} className="panel-scroll stack">
          {tab === 'web' ? (
            <WebSettings />
          ) : tab === 'devices' ? (
            <Devices onUpdate={() => panel({ view: 'settings', tab: 'about' })} />
          ) : tab === 'models' && info.linked && !canConfigure(info) ? (
            <>
              <h3>{info.linked.name}的模型</h3>
              <p className="hint">输入框旁可以切换模型。请在主服务或管理设备上更改模型设置。</p>
              {info.services
                .filter((s) => s.models.length)
                .map((s) => (
                  <div key={s.id}>
                    <h4>{s.name}</h4>
                    {s.models.map((m) => (
                      <p key={m.id}>{m.name}</p>
                    ))}
                  </div>
                ))}
            </>
          ) : tab === 'models' ? (
            <>
              {info.services.some((s) => s.models.length > 0) && (
                <section>
                  {info.linked && <p className="hint">正在管理“{info.linked.name}”上的模型。</p>}
                  <h4>新对话和项目的默认选择</h4>
                  <Row tail={<ChevronRight />} onClick={() => showPicker('default')}>
                    {model?.name || '选择模型'}
                    <small>
                      {service?.name} · {modeLabels[info.defaults.web]}
                    </small>
                  </Row>
                </section>
              )}
              <div>
                {info.services.some((s) => s.models.length > 0) && <h4>模型服务</h4>}
                {info.services.filter(legacyOpenAI).map((s) => (
                  <Row
                    key={s.id}
                    icon={<Server />}
                    tail={<ChevronRight />}
                    onClick={() => panel({ view: 'connect', service: s })}
                  >
                    OpenAI 旧配置<small>已停用，可移除</small>
                  </Row>
                ))}
                {info.extended_search &&
                  info.services.filter(deepseekSource).map((s) => (
                    <Row
                      key={s.id}
                      icon={<Server />}
                      tail={<ChevronRight />}
                      onClick={() => panel({ view: 'connect', service: s })}
                    >
                      {s.name}
                      <small>已沿用搜索密钥，选择模型</small>
                    </Row>
                  ))}
                {info.services
                  .filter((s) => s.models.length && !legacyOpenAI(s))
                  .map((s) => (
                    <Row
                      key={s.id}
                      icon={<Server />}
                      tail={<ChevronRight />}
                      onClick={() => panel({ view: 'connect', service: s })}
                    >
                      {s.name}
                      <small>{s.models.map((m) => m.name).join('、')}</small>
                    </Row>
                  ))}
                <Row className="accent" icon={<Plus />} onClick={() => panel({ view: 'connect' })}>
                  接入模型
                </Row>
              </div>
            </>
          ) : (
            <>
              <Installation />
              <section>
                <h4>本机数据</h4>
                <TransferLink />
                {!info.linked &&
                  (loc ? (
                    <p className="path">{loc}</p>
                  ) : (
                    <button
                      className="quiet"
                      onClick={() => run(async () => setLoc(await api<string>({ op: 'location' })))}
                    >
                      查看存储位置
                    </button>
                  ))}
                <Problem text={error} />
              </section>
            </>
          )}
        </div>
      </div>
    </>
  )
}
