import { useState } from 'react'
import { Folder, FolderPlus } from 'lucide-react'
import { BackStep, Header, SearchField, Problem, Row, useAction } from './primitives'
import { api } from './api'
import type { Doc } from './schema'
import { useSession } from './workspace'

export function SaveCopy({ file }: { file: Doc }) {
  const { info, refresh, popPanel, notice } = useSession()
  const projects = info.spaces.filter(
    (s) => s.kind === 'project' && !s.archived && s.id !== file.space,
  )
  const { error, busy, run, setError } = useAction()
  const [create, choose] = useState(false)
  const [title, name] = useState('')
  const [query, search] = useState('')
  const adding = create || !projects.length
  const save = (destination: { project: string } | { new: string }, label: string) =>
    run(async () => {
      const copy = await api<Doc>({
        op: 'save_copy',
        id: file.id,
        version: file.version,
        destination,
      })
      popPanel()
      notice('已保存到「' + label + '」' + (copy.name === file.name ? '' : ' · ' + copy.name))
      await refresh()
    })
  return (
    <>
      <Header title="另存到项目" previous />
      <div className="panel-scroll stack">
        <p className="file-warning">
          {file.name} · 第 {file.version} 版
        </p>
        <p className="hint">目标项目可以引用这份副本。原对话和其他版本留在原处。</p>
        <Problem text={error} />
        {adding ? (
          <form
            className="stack"
            onSubmit={(e) => {
              e.preventDefault()
              if (title.trim()) void save({ new: title.trim() }, title.trim())
            }}
          >
            {!!projects.length && (
              <BackStep
                onBack={() => {
                  choose(false)
                  setError('')
                }}
              />
            )}
            <label>
              新项目名称
              <input
                value={title}
                autoFocus
                maxLength={120}
                onChange={(e) => name(e.target.value)}
              />
            </label>
            <div className="actions">
              <button type="submit" className="primary" disabled={busy || !title.trim()}>
                新建并保存
              </button>
            </div>
          </form>
        ) : (
          <>
            {projects.length > 5 && (
              <SearchField label="查找目标项目" value={query} onChange={search} />
            )}
            <section>
              <Row
                icon={<FolderPlus />}
                disabled={busy}
                onClick={() => {
                  choose(true)
                  setError('')
                }}
              >
                新建项目
              </Row>
              {projects
                .filter((p) => p.title.toLowerCase().includes(query.toLowerCase().trim()))
                .map((p) => (
                  <Row
                    key={p.id}
                    icon={<Folder />}
                    disabled={busy}
                    onClick={() => save({ project: p.id }, p.title)}
                  >
                    {p.title}
                  </Row>
                ))}
            </section>
          </>
        )}
      </div>
    </>
  )
}
