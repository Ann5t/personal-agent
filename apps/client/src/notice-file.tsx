import { useEffect, useState } from 'react'
import { api, describe, download } from './api'
import { Busy, Header, Problem, Row, useAction } from './primitives'
import { isWeb } from './markup'
import type { Panel, Doc, Content } from './schema'
import { Pdf } from './pdf-view'
import { OriginalImage } from './files'
import { useSession } from './workspace'
import { Folder, ArrowUpRight } from 'lucide-react'

export function NoticeFile({
  previous,
  file,
  notice,
}: Extract<Panel, { view: 'noticeFile' }> & { previous: boolean }) {
  const [data, set] = useState<Content>()
  const [error, warn] = useState('')
  const { info, refresh, panel, notice: toast } = useSession()
  const { busy, error: issue, run } = useAction()
  const [selecting, choose] = useState(false)
  const projects = info.spaces.filter((s) => s.kind === 'project' && !s.archived)
  useEffect(() => {
    const controller = new AbortController()
    api<[Doc, string]>({ op: 'notice_file', id: file.id, notice }, controller.signal).then(
      ([document, text]) => {
        if (!controller.signal.aborted) set({ document, text, data: null, chunked: true })
      },
      (e) => {
        if (!controller.signal.aborted) warn(describe(e))
      },
    )
    return () => controller.abort()
  }, [notice, file.id])
  return (
    <>
      <Header title={file.name} previous={previous} />
      <div className="panel-scroll stack">
        <Problem text={error || issue} />
        {!error && !data && <Busy />}
        {data &&
          (selecting ? (
            <section>
              <h3>存入哪个项目？</h3>
              {projects.map((p) => (
                <Row
                  key={p.id}
                  icon={<Folder />}
                  disabled={busy}
                  onClick={() =>
                    run(async () => {
                      const [saved] = await api<[Doc, string]>({
                        op: 'notice_file',
                        notice,
                        id: file.id,
                        project: p.id,
                      })
                      await refresh()
                      choose(false)
                      toast('已保存到「' + p.title + '」')
                      panel({ view: 'file', id: saved.id, version: saved.version })
                    })
                  }
                >
                  {p.title}
                </Row>
              ))}
            </section>
          ) : data.document.mime === 'application/pdf' ? (
            <Pdf standalone value={data} initial={1} />
          ) : data.document.mime.startsWith('image/') ? (
            <OriginalImage doc={data.document} />
          ) : data.text ? (
            <>
              <small>提取的文字，原件可下载查看</small>
              <div className="cached-attachment">{data.text}</div>
            </>
          ) : (
            <p>暂时无法直接预览，可以下载原件。请先核对来源，再用相应的软件打开。</p>
          ))}
        {!selecting && isWeb(file.url) && (
          <a className="news-link" target="_blank" rel="noopener noreferrer" href={file.url}>
            网站原件 <ArrowUpRight />
          </a>
        )}
      </div>
      {data && (
        <footer className="panel-foot">
          {selecting ? (
            <button className="subtle" disabled={busy} onClick={() => choose(false)}>
              取消
            </button>
          ) : (
            <>
              {!!projects.length && (
                <button className="subtle" onClick={() => choose(true)}>
                  存入项目
                </button>
              )}
              <button className="primary" disabled={busy} onClick={() => run(() => download(data))}>
                下载原件
              </button>
            </>
          )}
        </footer>
      )}
    </>
  )
}
