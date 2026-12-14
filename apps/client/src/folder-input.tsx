import { useMemo, useRef, useState, useEffect } from 'react'
import { FolderPlus } from 'lucide-react'
import { Header, Icon, Problem, Busy, useAction } from './primitives'
import { bytes, type Doc, type Space } from './schema'
import { api, uploads } from './api'
import { useSession } from './workspace'
import './folder-input.css'

export type LocalSource = { root: string; path: string; file: File }
export function classifyPath(path: string) {
  const parts = path.split('/')
  if (
    !parts.length ||
    parts.some(
      (p) =>
        !p ||
        p.endsWith('.') ||
        p.trim() !== p ||
        /[\\:*?"<>|\u0000-\u001f\u007f\u202a-\u202e\u2066-\u2069]/.test(p) ||
        /^(?:com[0-9¹²³]|lpt[0-9¹²³]|con|prn|aux|nul|conin\$|conout\$|clock\$)\s*(?:\.|$)/i.test(p),
    )
  )
    return '路径不支持'
  if (
    parts.some((p) =>
      /^(?:\.git|\.hg|\.svn|\.ssh|\.gnupg|\.aws|\.azure|\.kube|\.docker|\.cargo\/credentials|\.npmrc|\.netrc|\.pypirc|\.git-credentials|\.yarnrc(?:\.yml)?|\.env(?:\..+)?|local\.properties|keystore\.properties|credentials(?:\..*)?|id_(?:rsa|ed25519|dsa|ecdsa)(?:\..+)?|secrets?(?:\..*)?|.*\.(?:keystore|jks|p12|pfx|pem|key|kdbx|mobileprovision))$/i.test(
        p,
      ),
    )
  )
    return '可能含凭据或历史'
  if (
    parts.some((p) =>
      /^(?:node_modules|bower_components|target|build|\.gradle|\.cache|dist|out|coverage|\.venv|venv|__pycache__|\.pytest_cache|\.next|\.nuxt|\.idea|\.vs|\.DS_Store|thumbs\.db|.*\.py[co])$/i.test(
        p,
      ),
    )
  )
    return '依赖或构建产物'
  if (new TextEncoder().encode(path).length > 225) return '路径较长'
  return ''
}

export function FolderInput({ space }: { space: Space }) {
  const { panel, info } = useSession()
  const ref = useRef<HTMLInputElement>(null)
  if (info.platform === 'android' || !('webkitdirectory' in document.createElement('input')))
    return null
  return (
    <>
      <input
        type="file"
        aria-label="选择项目文件夹"
        tabIndex={-1}
        hidden
        multiple
        ref={(el) => {
          ref.current = el
          el?.setAttribute('webkitdirectory', '')
        }}
        onChange={(e) => {
          const entries = Array.from(e.currentTarget.files || []).map((file) => {
            const [root, ...pieces] = file.webkitRelativePath.split('/')
            return { root, path: pieces.join('/'), file }
          })
          if (entries.length) panel({ view: 'importFolder', space, entries })
          e.currentTarget.value = ''
        }}
      />
      <Icon label="导入文件夹" onClick={() => ref.current?.click()}>
        <FolderPlus />
      </Icon>
    </>
  )
}

type Selection = { space: Space; entries: LocalSource[]; previous: boolean }

export function ImportFolder({ space, entries, previous }: Selection) {
  const { refresh, notice, back } = useSession()
  const [query, filter] = useState('')
  const [count, more] = useState(60)
  const [saving, commit] = useState(false)
  const [progress, report] = useState('')
  const [replace, ask] = useState<Doc | null>(null)
  const [file, stage] = useState<File>()
  const { busy, error, run } = useAction()
  const active = useRef<AbortController | null>(null)
  useEffect(() => () => active.current?.abort(), [])
  const root = entries[0].root
  const items = useMemo(
    () => entries.map((item) => ({ ...item, why: classifyPath(item.path) })),
    [entries],
  )
  const [included, select] = useState(
    () => new Set(items.filter((item) => !item.why).map((item) => item.path)),
  )
  const chosen = items.filter((i) => included.has(i.path))
  const ignored = items.filter((i) => i.why)
  const seen = items.filter(
    (i) => i.path.toLowerCase().includes(query.trim().toLowerCase()) && !i.why,
  )
  const size = chosen.reduce((sum, i) => sum + i.file.size, 0)
  const name = root + '.zip'
  const importNow = () =>
    run(async () => {
      const ctrl = new AbortController()
      active.current = ctrl
      const alive = () => {
        if (ctrl.signal.aborted) throw new Error('已取消导入。')
      }
      try {
        const existing = await api<Doc[]>({ op: 'files', space: space.id }, ctrl.signal)
        const old = existing.find(
          (d) => d.name === name && d.shared && d.mime === 'application/zip',
        )
        if (!replace && old) {
          ask(old)
          return
        }
        if (replace && (old?.id !== replace.id || old.version !== replace.version))
          throw new Error('目录已有更新，请重新导入并核对。')
        let copy = file
        if (!copy) {
          const { ZipWriter, BlobWriter, BlobReader } = await import('@zip.js/zip.js')
          alive()
          const writer = new ZipWriter(new BlobWriter('application/zip'), {
            level: 0,
            useWebWorkers: false,
          })
          let n = 0
          const folded = new Set<string>()
          for (const { path, file, root: parent } of chosen) {
            const p = path.toLowerCase()
            if (folded.has(p) || parent !== root || !root || !path || classifyPath(path))
              throw new Error('目录含重名或无法读取的路径，请调整文件选择。')
            folded.add(p)
            if (n % 10 === 0) report('创建副本 · ' + n + ' / ' + chosen.length)
            await writer.add(path, new BlobReader(file), {
              signal: ctrl.signal,
              lastModDate: new Date(file.lastModified),
            })
            ++n
            alive()
          }
          const blob = await writer.close()
          alive()
          copy = new File([blob], name, { type: 'application/zip' })
          stage(copy)
        }
        report('保存到项目…')
        const files = await uploads([{ file: copy, shared: true }], true, (text) => {
          alive()
          report(text)
        })
        alive()
        commit(true)
        if (replace)
          await api({ op: 'revise', id: replace.id, base: replace.version, file: files[0] })
        else await api({ op: 'upload', space: space.id, files })
        await refresh()
        if (!ctrl.signal.aborted) {
          back()
          notice(replace ? '已保存目录新版本' : '已导入 ' + name)
        }
      } finally {
        active.current = null
        commit(false)
        report('')
      }
    })
  return (
    <>
      <Header title="导入文件夹" previous={previous} />
      <div className="panel-scroll stack">
        <div className="folder-title">
          <h3>{root}</h3>
          <p>
            {chosen.length} 份 · {bytes(size)}
          </p>
        </div>
        <p className="hint">
          将选中文件保存为「{space.title}」的 ZIP
          副本。不会同步改动原目录。项目提问时可按需读取，导入前请检查敏感内容。
        </p>
        {ignored.length > 0 && (
          <details className="folder-excluded">
            <summary>已跳过 {ignored.length} 份</summary>
            {ignored.slice(0, 60).map((i) => (
              <p key={i.path}>
                <b>{i.why}</b> · {i.path}
              </p>
            ))}
            {ignored.length > 60 && <small>仅列出前 60 份</small>}
          </details>
        )}
        {items.length > 12 && (
          <input
            type="search"
            aria-label="筛选文件路径"
            placeholder="筛选文件路径"
            value={query}
            onChange={(e) => {
              filter(e.target.value)
              more(60)
            }}
          />
        )}
        <div>
          {seen.slice(0, count).map((i) => (
            <label key={i.path} className="folder-pick">
              <input
                type="checkbox"
                checked={included.has(i.path)}
                disabled={busy}
                onChange={(e) => {
                  const next = new Set(included)
                  if (e.target.checked) next.add(i.path)
                  else next.delete(i.path)
                  select(next)
                  stage(undefined)
                  ask(null)
                }}
              />
              <span dir="auto">{i.path}</span>
              <small>{bytes(i.file.size)}</small>
            </label>
          ))}
          {count < seen.length && (
            <button className="quiet" onClick={() => more(count + 60)}>
              显示更多
            </button>
          )}
        </div>
        {chosen.length > 4096 || size > 64 * 1024 * 1024 ? (
          <p className="hint">
            可以保存和分项读取。若要一次展开整个目录进行隔离修改，请缩小选择范围。
          </p>
        ) : null}
        {progress && <p role="status">{progress}</p>}
        <Problem text={error} />
      </div>
      <footer className="panel-foot folder-save">
        {replace && (
          <p>同名目录已有第 {replace.version} 版。保存新版本会更新整份副本，旧版仍可恢复。</p>
        )}
        {busy && !saving && (
          <button className="quiet" onClick={() => active.current?.abort()}>
            取消
          </button>
        )}
        <button className="primary" disabled={busy || !chosen.length} onClick={importNow}>
          {busy ? <Busy /> : replace ? '保存为新版本' : '导入所选文件'}
        </button>
      </footer>
    </>
  )
}
