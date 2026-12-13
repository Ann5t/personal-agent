import { lazy, Suspense, useEffect, useState } from 'react'
import { api, describe } from './api'
import { Busy, Header, Problem } from './primitives'
import { isWeb } from './markup'
import type { Panel } from './schema'

const Pdf = lazy(() => import('./pdf'))
export function NoticePdf({
  previous,
  file,
  notice,
}: Extract<Panel, { view: 'noticePdf' }> & { previous: boolean }) {
  const [data, set] = useState('')
  const [error, warn] = useState('')
  useEffect(() => {
    const controller = new AbortController()
    api<string>({ op: 'notice_pdf', id: file.id, notice }, controller.signal)
      .then((result) => {
        if (!controller.signal.aborted) set(result)
      })
      .catch((e) => {
        if (!controller.signal.aborted) warn(describe(e))
      })
    return () => controller.abort()
  }, [notice, file.id])
  return (
    <>
      <Header title={file.name} previous={previous} />
      <div className="panel-scroll stack">
        <Problem text={error} />
        {!error &&
          (data ? (
            <Suspense fallback={<Busy />}>
              <Pdf
                standalone
                value={{ data, document: { ...file, version: 1 }, text: '' }}
                initial={1}
              />
            </Suspense>
          ) : (
            <Busy />
          ))}
        {isWeb(file.url) && (
          <a className="news-link" target="_blank" rel="noopener noreferrer" href={file.url}>
            打开网站原件
          </a>
        )}
      </div>
    </>
  )
}
