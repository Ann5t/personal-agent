import { useState, useRef, useEffect } from 'react'
import { Pencil, ChevronRight, Upload, Plus, BookOpen, Trash2 } from 'lucide-react'
import { api, describe } from './api'
import { Header, Icon, Row, BackStep, Problem, useAction, Busy, SearchField } from './primitives'
import { useSession } from './workspace'
import { classifyPath } from './folder-input'
import './skills.css'

type Item = {
  name: string
  id: string
  revision: number
  space: string | null
  automatic: boolean
  description: string
}
type Skill = Item & { body: string; resources: Record<string, string> }
function newSkill(space: string | null, body = ''): Skill {
  return {
    id: '',
    revision: 0,
    space,
    name: '',
    description: '',
    body,
    resources: {},
    automatic: false,
  }
}
async function textFile(file: File) {
  const data = await new Response(file).arrayBuffer()
  return new TextDecoder('utf-8', { fatal: true }).decode(data)
}

async function review(files: File[]) {
  const paths = files.map((file) => ({
    file,
    path: file.webkitRelativePath?.split('/').slice(1).join('/') || file.name,
  }))
  const root = files.length === 1 ? paths[0] : paths.find((f) => f.path === 'SKILL.md')
  if (!root || root.file.size > 512 * 1024)
    throw new Error('请打开 SKILL.md，或选择直接包含它的技能目录。')
  const skill = await api<Skill>({ op: 'parse_skill', text: await textFile(root.file) })
  const ignored: string[] = []
  let n = 0,
    bytes = 0
  const resources: Record<string, string> = Object.create(null)
  for (const { path, file } of paths) {
    if (file === root.file) continue
    if (
      !/^(?:references|scripts|assets)\//.test(path) ||
      classifyPath(path) ||
      path.split('/').some((p) => p.startsWith('.')) ||
      n >= 512 ||
      bytes + file.size > 2 * 1024 * 1024
    ) {
      ignored.push(path)
      continue
    }
    try {
      const data = await textFile(file)
      if (data.includes('\0')) throw new Error('binary')
      resources[path] = data
      n++
      bytes += file.size
    } catch {
      ignored.push(path)
    }
  }
  return { skill: { ...skill, resources }, ignored }
}

export function Skills({
  space,
  choose,
  previous,
  visible,
  from,
}: {
  space?: string
  choose?: boolean
  previous: boolean
  visible: boolean
  from?: string
}) {
  const { draft, update, close, focus, info, notice, refresh, space: current } = useSession()
  const context = info.spaces.find((s) => s.id === space)
  const project = context?.kind === 'project' ? context.id : context?.parent || null
  const [opened, view] = useState<Skill | undefined>(() =>
    from ? newSkill(project, from) : undefined,
  )
  const [ignored, ignore] = useState<string[]>([])
  const [items, set] = useState<Item[]>()
  const [term, filter] = useState('')
  const [removing, remove] = useState(false)
  const md = useRef<HTMLInputElement>(null),
    folder = useRef<HTMLInputElement>(null)
  const { error, setError, run, busy } = useAction()
  const clear = () => {
    view(undefined)
    remove(false)
    ignore([])
    setError('')
  }
  const previousStep = () => {
    if (removing) {
      remove(false)
      setError('')
    } else clear()
  }
  useEffect(() => {
    if (!visible || opened) return
    const c = new AbortController()
    api<Item[]>({ op: 'skills', space }, c.signal).then(set, (e) => {
      if (!c.signal.aborted) setError(describe(e))
    })
    return () => c.abort()
  }, [visible, opened, space, info.revision, setError])
  const edit = (item: Item) =>
    run(async () => {
      view(await api<Skill>({ op: 'skill', id: item.id, revision: item.revision }))
    })
  const insert = (item: Item) => {
    if ((current?.id || '') !== (space || '')) {
      setError('已切换对话，请回到原处重新选择。')
      return
    }
    const prior = draft.text === '/' ? '' : draft.text.replace(/^\/skill:\S+(?:\s|$)/, '')
    update({
      text: '/skill:' + item.name + ' ' + prior,
      skill_ref: { id: item.id, revision: item.revision },
    })
    close()
    focus()
  }
  const save = () =>
    run(async () => {
      if (!opened) return
      if (removing) await api({ op: 'remove_skill', id: opened.id, revision: opened.revision })
      else await api({ op: 'save_skill', input: opened })
      set(undefined)
      clear()
      notice(removing ? '已删除技能' : '已保存技能')
      await refresh()
    })
  const importSelected = (input: HTMLInputElement) => {
    const selected = Array.from(input.files || [])
    input.value = ''
    if (!selected.length) return
    void run(async () => {
      const { skill, ignored } = await review(selected)
      ignore(ignored)
      view({ ...skill, space: project })
    })
  }
  const change = (values: Partial<Skill>) => {
    if (opened) view({ ...opened, ...values })
  }
  const available = items?.filter((i) =>
    (i.name + ' ' + i.description).toLocaleLowerCase().includes(term.trim().toLocaleLowerCase()),
  )
  const folderSupported =
    info.platform !== 'android' && 'webkitdirectory' in document.createElement('input')
  return (
    <>
      <Header
        title={
          removing
            ? '删除技能'
            : opened
              ? opened.id
                ? '编辑技能'
                : '添加技能'
              : choose
                ? '选择技能'
                : '技能'
        }
        previous={previous || !!opened}
      />
      {opened && <BackStep onBack={previousStep} />}
      <div
        className="panel-scroll stack skill-list"
        key={opened ? (removing ? 'delete' : 'edit') : 'list'}
      >
        {opened ? (
          removing ? (
            <p>删除“{opened.name}”后，所有已连接设备都将停用这项技能。已有回答会保留。</p>
          ) : (
            <>
              <label>
                技能名
                <input
                  autoCapitalize="none"
                  spellCheck={false}
                  value={opened.name}
                  placeholder="例如 实验报告"
                  maxLength={64}
                  onChange={(e) => change({ name: e.target.value })}
                />
              </label>
              <label>
                何时使用
                <textarea
                  rows={2}
                  value={opened.description}
                  maxLength={1024}
                  placeholder="什么情况下需要这套步骤"
                  onChange={(e) => change({ description: e.target.value })}
                />
              </label>
              <label>
                操作步骤
                <textarea
                  rows={7}
                  value={opened.body}
                  placeholder="说明要做什么，怎样检查结果"
                  onChange={(e) => change({ body: e.target.value })}
                />
              </label>
              {!!ignored.length && (
                <details className="hint">
                  <summary>未导入 {ignored.length} 项</summary>仅导入 references、scripts 和 assets
                  中的少量文字文件。其他文件可作为资料使用。
                  {ignored.map((p) => (
                    <div key={p}>{p}</div>
                  ))}
                </details>
              )}
              {Object.keys(opened.resources).length > 0 && (
                <details className="skill-resources">
                  <summary>核对参考文件 · {Object.keys(opened.resources).length}</summary>
                  {Object.entries(opened.resources).map(([name, text]) => (
                    <details key={name}>
                      <summary>{name}</summary>
                      <pre>{text}</pre>
                      <button
                        type="button"
                        className="quiet"
                        onClick={() => {
                          const resources = { ...opened.resources }
                          delete resources[name]
                          change({ resources })
                        }}
                      >
                        移出技能
                      </button>
                    </details>
                  ))}
                </details>
              )}
              {!opened.id && project ? (
                <label>
                  保存到
                  <select
                    value={opened.space || ''}
                    onChange={(e) => change({ space: e.target.value || null })}
                  >
                    <option value={project}>本项目</option>
                    <option value="">全部对话</option>
                  </select>
                </label>
              ) : (
                <span className="hint">适用范围 · {opened.space ? '本项目' : '全部对话'}</span>
              )}
              <label className="check memory-check">
                <input
                  type="checkbox"
                  checked={opened.automatic}
                  onChange={(e) => change({ automatic: e.target.checked })}
                />
                允许助手按需使用
              </label>
              <p className="hint">
                {opened.automatic
                  ? '适用范围内的对话会将名称和说明发给所选模型，按需读取步骤和参考文件。'
                  : '手动选用时才将步骤和所需参考文件交给所选模型。'}
                请先核对内容。技能不能授予权限或自行执行脚本。
              </p>
            </>
          )
        ) : (
          <>
            {items && items.length > 5 && (
              <SearchField label="查找技能" value={term} onChange={filter} />
            )}
            {!items && !error && <Busy />}
            {items?.length === 0 && (
              <div className="skill-intro">
                <BookOpen />
                <h3>把常用步骤留给下次</h3>
                <p>比如整理实验数据时，总是保留原始读数，核对单位，再画图。</p>
              </div>
            )}
            {!!items?.length && choose && <p className="hint">选一次，只用于下一条消息。</p>}
            {available?.map((i) => {
              const duplicate =
                choose && !i.space && items?.some((j) => j.name === i.name && !!j.space)
              return (
                <div className="skill-row" key={i.id}>
                  <Row
                    disabled={busy || duplicate}
                    onClick={() => (choose ? insert(i) : edit(i))}
                    tail={choose ? undefined : <ChevronRight />}
                  >
                    {i.name}
                    <small>
                      {i.space ? '本项目' : '全部对话'}
                      {i.automatic ? ' · 按需使用' : ''}
                      {duplicate ? ' · 同名时优先项目技能' : ''}
                    </small>
                    <small className="skill-note">{i.description}</small>
                  </Row>
                  {choose && (
                    <Icon label={'编辑技能 ' + i.name} disabled={busy} onClick={() => edit(i)}>
                      <Pencil />
                    </Icon>
                  )}
                </div>
              )
            })}
            {!!items?.length && available?.length === 0 && <p>没有找到匹配的技能。</p>}
            <div className="skill-set">
              <Row icon={<Plus />} disabled={busy} onClick={() => view(newSkill(project))}>
                新建技能
              </Row>
              <Row icon={<Upload />} disabled={busy} onClick={() => md.current?.click()}>
                导入 SKILL.md
              </Row>
              {folderSupported && (
                <Row icon={<Upload />} disabled={busy} onClick={() => folder.current?.click()}>
                  导入技能目录
                </Row>
              )}
              <input
                type="file"
                hidden
                aria-label="选择技能文件"
                ref={md}
                onChange={(e) => importSelected(e.currentTarget)}
              />
              <input
                type="file"
                hidden
                aria-label="选择技能目录"
                multiple
                ref={(el) => {
                  if (el) el.setAttribute('webkitdirectory', '')
                  folder.current = el
                }}
                onChange={(e) => importSelected(e.currentTarget)}
              />
            </div>
            <p className="hint">
              在消息框输入 / 选择技能。导入时先在主设备上读取 SKILL.md，确认保存后才能使用。
            </p>
          </>
        )}
        <Problem text={error} />
      </div>
      {opened && (
        <footer className="panel-foot">
          {!removing && opened.id && (
            <Icon label="删除技能" disabled={busy} onClick={() => remove(true)}>
              <Trash2 />
            </Icon>
          )}
          <button className="quiet" disabled={busy} onClick={previousStep}>
            取消
          </button>
          <button className="primary" disabled={busy} onClick={save}>
            {busy ? <Busy /> : removing ? '确认删除' : '保存技能'}
          </button>
        </footer>
      )}
    </>
  )
}
