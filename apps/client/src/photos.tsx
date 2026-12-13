import { useEffect, useRef, useState } from 'react'
import { FileText, Image as Picture } from 'lucide-react'
import type { Citation } from './schema'
import { useSession } from './workspace'
import { api } from './api'
import './photos.css'

// A short, in-memory cache only. Nothing goes into browser storage, model input, or a remote CDN.
const cache = new Map<string, string>()

export function Photo({ id, version, label }: { id: string; version: number; label?: string }) {
  const { info } = useSession()
  const identity = [info.linked?.id || 'local', id, version].join('/')
  const ref = useRef<HTMLSpanElement>(null)
  const [loaded, setLoaded] = useState<{ identity: string; url: string }>()
  const src = loaded?.identity === identity ? loaded.url : cache.get(identity)
  useEffect(() => {
    const node = ref.current
    if (!node || cache.has(identity)) return
    let request: AbortController | undefined
    const observer = new IntersectionObserver(
      ([entry]) => {
        if (!entry.isIntersecting) {
          request?.abort()
          request = undefined
          return
        }
        if (request) return
        request = new AbortController()
        const { signal } = request
        void api<string | null>({ op: 'thumbnail', id, version }, signal)
          .then((result) => {
            if (signal.aborted) return
            const url = result ? 'data:image/jpeg;base64,' + result : ''
            if (url) {
              cache.set(identity, url)
              const oldest = cache.keys().next().value
              if (cache.size > 24 && oldest) cache.delete(oldest)
            }
            setLoaded({ identity, url })
            observer.disconnect()
          })
          .catch(() => {
            if (!signal.aborted) setLoaded({ identity, url: '' })
          })
      },
      { rootMargin: '120px 0px' },
    )
    observer.observe(node)
    return () => {
      observer.disconnect()
      request?.abort()
    }
  }, [id, version, identity])
  return (
    <span className="photo" ref={ref}>
      {src ? (
        <img
          src={src}
          decoding="async"
          alt=""
          onError={() => {
            cache.delete(identity)
            setLoaded({ identity, url: '' })
          }}
        />
      ) : (
        <>
          <Picture aria-hidden="true" />
          {label && src === '' && <span>{label}</span>}
        </>
      )}
    </span>
  )
}

export function MessageFiles({ links }: { links: Citation[] }) {
  const { thread, info, panel } = useSession()
  const open = (c: Citation) => panel({ view: 'file', id: c.id, version: c.version, page: c.page })
  const groups: { photo: boolean; files: Citation[] }[] = []
  for (const file of links) {
    const doc = thread?.files.find((s) => s.id === file.id)
    const photo =
      !!info.thumbnails &&
      (doc?.version === file.version
        ? doc.mime.startsWith('image/')
        : /\.(jpeg|png|jpg|gif|webp)$/i.test(file.title))
    const tail = groups.at(-1)
    if (photo && tail?.photo) tail.files.push(file)
    else groups.push({ photo, files: [file] })
  }
  return (
    <>
      {groups.map(({ photo, files }) => {
        const c = files[0]
        return photo ? (
          <div key={c.id} className={'message-photos' + (files.length === 1 ? ' solo' : '')}>
            {files.map((f) => (
              <button
                className="photo-open"
                key={f.id}
                aria-label={f.title}
                onClick={() => open(f)}
              >
                <Photo id={f.id} version={f.version} label={f.title} />
              </button>
            ))}
          </div>
        ) : (
          <button key={c.id} className="file-link" onClick={() => open(c)}>
            <FileText />
            <span>{c.title}</span>
            {c.page && <small>第 {c.page} 页</small>}
          </button>
        )
      })}
    </>
  )
}
