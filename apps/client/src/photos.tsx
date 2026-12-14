import { useEffect, useRef, useState } from 'react'
import { FileText, Image as Picture } from 'lucide-react'
import type { Citation, Thread } from './schema'
import { useSession } from './workspace'
import { api } from './api'
import { fileLabels } from './file-labels'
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

export function referencesPhoto(thread: Thread | undefined, file: Citation) {
  const doc = thread?.files.find((s) => s.id === file.id)
  return (
    !!doc &&
    (doc.version === file.version
      ? doc.mime.startsWith('image/')
      : /\.(jpeg|png|jpg|gif|webp|bmp|heic|tiff?|avif)$/i.test(file.title))
  )
}

// A temporary vision choice expires after sending. Warn locally when a
// follow-up needs it again, without submitting drafts or auto-switching.
export function followsPhoto(thread: Thread | undefined, text: string) {
  const q = text.trim()
  if (
    !thread ||
    !q ||
    /换个话题|新话题|另一个问题|(?:不用|不看|不要|忽略)(?:看)?(?:之前的)?(?:图|照片|附件)|新任务|联网|搜索|new topic|ignore (?:the )?(?:images?|photo)/i.test(
      q,
    )
  )
    return false
  const direct =
    /照片|相片|截图|[这哪那上两几]张|第\s*[\d一二三四五六七八九十]+\s*张|图[一二三四五六七八九十\d]|图[片上中里]|我拍|photo|picture|image|screenshot/i.test(
      q,
    )
  if (
    !direct &&
    !/角度|[左右](?:上|下|边|侧)|颜色|背景|裁剪|构图|画面|图案|看得清|放大|中间的|镜头|color|colour|background|top (?:left|right)|crop/i.test(
      q,
    )
  )
    return false
  const recent = thread.messages.slice(-2)
  if (
    recent.some((m) =>
      [...m.details.files, ...m.details.citations].some(
        (c) => c.id && !c.url && referencesPhoto(thread, c),
      ),
    )
  )
    return true
  return (
    direct &&
    thread.files.some(
      (f) =>
        f.mime.startsWith('image/') && f.space === thread.space.id && f.origin === 'attachment',
    )
  )
}

export function MessageFiles({ links }: { links: Citation[] }) {
  const { thread, panel } = useSession()
  const labels = fileLabels(links.map((f) => f.title))
  const label = (f: Citation) => labels[links.indexOf(f)]
  const open = (c: Citation) => panel({ view: 'file', id: c.id, version: c.version, page: c.page })
  const groups: { photo: boolean; files: Citation[] }[] = []
  for (const file of links) {
    const photo = referencesPhoto(thread, file)
    const tail = groups.at(-1)
    if (photo && tail?.photo) tail.files.push(file)
    else groups.push({ photo, files: [file] })
  }
  return (
    <>
      {groups.map(({ photo, files }) => {
        const c = files[0]
        const available = thread?.files.some((f) => f.id === c.id)
        return photo ? (
          <div
            key={c.id + ':' + c.version}
            className={'message-photos' + (files.length === 1 ? ' solo' : '')}
          >
            {files.map((f) => (
              <button
                className="photo-open"
                key={f.id + ':' + f.version}
                aria-label={label(f)}
                onClick={() => open(f)}
              >
                <Photo id={f.id} version={f.version} label={f.title} />
              </button>
            ))}
          </div>
        ) : (
          <button
            key={c.id + ':' + c.version}
            className="file-link"
            disabled={!available}
            onClick={() => open(c)}
          >
            <FileText />
            <span>{label(c)}</span>
            {available ? c.page && <small>第 {c.page} 页</small> : <small>原件不可用</small>}
          </button>
        )
      })}
    </>
  )
}
