import { memo } from 'react'
import Markdown from 'react-markdown'
import gfm from 'remark-gfm'

export function isWeb(url?: string): url is string {
  if (!url || !/^https?:\/\//i.test(url)) return false
  try {
    const parsed = new URL(url)
    return !!parsed.hostname && !parsed.username && !parsed.password
  } catch {
    return false
  }
}

export const Markup = memo(function Markup({ text }: { text: string }) {
  return (
    <div className="markup">
      <Markdown
        remarkPlugins={[gfm]}
        skipHtml
        components={{
          a: ({ href, children }) =>
            isWeb(href) ? (
              <a href={href} target="_blank" rel="noopener noreferrer">
                {children}
              </a>
            ) : (
              <span>{children}</span>
            ),
          img: ({ src, alt }) =>
            isWeb(src) ? (
              <a href={src} target="_blank" rel="noopener noreferrer">
                {alt || '查看原图'}
              </a>
            ) : null,
          table: ({ children }) => (
            <div className="table-scroll">
              <table>{children}</table>
            </div>
          ),
          input: ({ checked }) => <span>{checked ? '☑' : '☐'}</span>,
        }}
      >
        {text}
      </Markdown>
    </div>
  )
})
