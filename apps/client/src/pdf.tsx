import { FindInDocument } from './find-in-document'
import { useEffect, useRef, useState } from 'react'
import type { PDFDocumentProxy, RenderTask } from 'pdfjs-dist/legacy/build/pdf.mjs'
import { ChevronLeft, ChevronRight, ZoomIn, Shrink, Expand, Minimize2, Search } from 'lucide-react'
import { openBook, indexPages, TextLayer } from './pdf-load'
import { api, binary, original } from './api'
import { Icon, Busy } from './primitives'
import type { Content } from './schema'
import { useCursor } from './cursor'
import './pdf.css'

const normalized = (s: string) => s.normalize('NFKC').toLowerCase().replace(/\s/g, '')
function highlight(layer: HTMLElement, query: string) {
  const value = normalized(query)
  const items = Array.from(layer.querySelectorAll('span')).filter((el) => !el.childElementCount)
  if (!value) {
    items.forEach((el) => el.classList.remove('paper-match'))
    return
  }
  let text = ''
  const parts = items.map((el) => {
    const start = text.length
    text += normalized(el.textContent || '')
    return [start, text.length]
  })
  let match = text.indexOf(value)
  let first: HTMLElement | undefined
  for (let i = 0; i < items.length; i++) {
    const [start, end] = parts[i]
    while (match >= 0 && match + value.length <= start)
      match = text.indexOf(value, match + value.length)
    const found = end > start && match >= 0 && match < end
    items[i].classList.toggle('paper-match', found)
    if (found) first ??= items[i]
  }
  first?.scrollIntoView({ block: 'nearest', inline: 'nearest' })
}

export default function Pdf({
  value,
  initial,
  onPage,
  standalone = false,
}: {
  value: Pick<Content, 'data' | 'text'> & {
    document: Pick<Content['document'], 'id' | 'digest' | 'version'> & { size?: number }
  }
  initial: number
  onPage?: (n: number) => void
  standalone?: boolean
}) {
  const { document: file, data } = value
  const [book, loaded] = useState<PDFDocumentProxy>()
  const [number, step] = useState(Math.max(1, initial))
  const [input, setInput] = useState(String(number))
  const [zoom, enlarge] = useState(1)
  const [failed, fail] = useState(false)
  const [interrupted, setInterrupted] = useState(false)
  const [attempt, retry] = useState(0)
  const reading = useRef<ReturnType<typeof openBook> | null>(null)
  const [warning, warn] = useState('')
  const [ready, setReady] = useState(0)
  const [width, resize] = useState(0)
  const [large, expand] = useState(false)
  const [finding, openFind] = useState(false)
  const [term, setTerm] = useState('')
  const query = useRef('')
  query.current = term
  useEffect(() => {
    if (wrap.current) highlight(wrap.current, term)
  }, [term, ready])
  const view = useRef<HTMLDivElement>(null)
  const wrap = useRef<HTMLDivElement>(null)
  const spot = 'pdf:' + file.id + ':' + file.version
  const anchor = useRef(0)
  const cursor = useCursor(spot)
  useEffect(() => {
    let valid = true
    if (!data && !file.size) {
      fail(true)
      return
    }
    let task: ReturnType<typeof openBook>
    try {
      task = openBook(
        data
          ? binary(data)
          : {
              size: file.size!,
              async read(start, end, signal) {
                return new Uint8Array(
                  await (await original(file, [start, end], signal)).arrayBuffer(),
                )
              },
            },
        () => {
          if (valid) setInterrupted(true)
        },
      )
    } catch {
      fail(true)
      return
    }
    reading.current = task
    const watch = setTimeout(
      () => {
        if (valid) {
          fail(true)
          if (!data) setInterrupted(true)
          void task.destroy().catch(() => {})
        }
      },
      data ? 16000 : 60000,
    )
    Promise.all([
      task.promise,
      standalone
        ? null
        : cursor.load().catch(() => {
            if (valid) warn('暂时无法读取上次的页码。')
            return null
          }),
    ])
      .then(([doc, saved]) => {
        if (!valid) return
        clearTimeout(watch)
        const n = Math.min(
          doc.numPages,
          Math.max(1, (attempt && anchor.current) || initial || saved?.page || 1),
        )
        step(n)
        anchor.current = n
        loaded(doc)
        if (standalone) return
        if (!value.text) {
          void indexPages(doc)
            .then(async (pages) => {
              if (!valid) return
              if (!pages.join('').trim()) {
                warn('没有可搜索的文字。可以查看原页或下载。')
                return
              }
              await api({
                op: 'index_pdf',
                id: file.id,
                version: file.version,
                digest: file.digest,
                pages,
              })
            })
            .catch(() => {
              if (valid) warn('未建立文字索引，仍可查看原页。')
            })
        } else if (doc.numPages > value.text.split('\f').length)
          warn('仅前 ' + value.text.split('\f').length + ' 页有文字索引。')
      })
      .catch(() => {
        if (valid) fail(true)
      })
    return () => {
      valid = false
      clearTimeout(watch)
      reading.current = null
      void task.destroy().catch(() => {})
    }
  }, [data, file.id, file.version, file.size, cursor, initial, standalone, attempt])
  useEffect(() => {
    const el = view.current
    if (!el || !book) return
    const update = () => {
      if (el.clientWidth > 0) resize(el.clientWidth)
    }
    const observer = new ResizeObserver(update)
    update()
    observer.observe(el)
    return () => observer.disconnect()
  }, [book])
  useEffect(() => {
    if (!book) return
    setInput(String(number))
    onPage?.(number)
    if (standalone) return
    if (anchor.current === number) return
    anchor.current = number
    void cursor
      .save({ page: number, anchor: '', offset: 0, bottom: false })
      .then((accepted) => {
        if (!accepted) warn('另一台设备也在阅读。再次翻页会保存这里的进度。')
        else warn((message) => (message.startsWith('另一台设备') ? '' : message))
      })
      .catch(() => warn('暂时无法保存阅读位置。'))
  }, [book, number, cursor, onPage, standalone])
  useEffect(() => {
    const target = wrap.current
    if (!book || !target || !width) return
    let valid = true
    let render: RenderTask | undefined
    let layer: TextLayer | undefined
    const watch = setTimeout(() => {
      if (valid) {
        valid = false
        render?.cancel()
        setInterrupted(true)
        void reading.current?.destroy().catch(() => {})
      }
    }, 60000)
    async function draw(doc: PDFDocumentProxy, el: HTMLDivElement) {
      setReady(0)
      const page = await doc.getPage(number)
      if (!valid) return
      const natural = page.getViewport({ scale: 1 })
      const scale = (width * zoom) / natural.width
      const viewport = page.getViewport({ scale })
      if (!Number.isFinite(scale) || viewport.width > 12000 || viewport.height > 24000)
        throw Error('size')
      const ratio = Math.min(
        Math.max(devicePixelRatio, 1.5),
        2.6,
        Math.sqrt(6_000_000 / (viewport.width * viewport.height)),
      )
      const canvas = document.createElement('canvas')
      canvas.width = Math.ceil(viewport.width * ratio)
      canvas.height = Math.ceil(viewport.height * ratio)
      canvas.setAttribute('role', 'img')
      canvas.setAttribute('aria-label', '第 ' + number + ' 页')
      canvas.style.width = viewport.width + 'px'
      canvas.style.height = viewport.height + 'px'
      const text = document.createElement('div')
      text.className = 'page-text'
      text.style.setProperty('--total-scale-factor', String(viewport.scale * viewport.userUnit))
      el.style.width = canvas.style.width
      el.style.height = canvas.style.height
      el.textContent = ''
      el.append(canvas, text)
      render = page.render({
        canvas,
        viewport,
        transform: [ratio, 0, 0, ratio, 0, 0],
        background: '#fff',
      })
      await render.promise
      if (!valid) return
      clearTimeout(watch)
      setReady(number)
      try {
        const source = await page.getTextContent()
        if (!valid) return
        layer = new TextLayer({ textContentSource: source, container: text, viewport })
        await layer.render()
        if (valid && query.current) highlight(text, query.current)
      } catch {
        if (valid) warn('本页只能查看，无法选取文字。')
      }
    }
    void draw(book, target).catch(() => {
      clearTimeout(watch)
      if (valid) fail(true)
    })
    return () => {
      clearTimeout(watch)
      valid = false
      render?.cancel()
      layer?.cancel()
    }
  }, [book, number, zoom, width])
  useEffect(() => {
    const el = view.current?.closest('.layer')
    el?.classList.toggle('wide-page', large)
    return () => {
      el?.classList.remove('wide-page')
    }
  }, [large, book])
  if (interrupted)
    return (
      <div className="paper-loading" role="status">
        原页读取中断
        <button
          className="subtle"
          onClick={() => {
            fail(false)
            setInterrupted(false)
            setReady(0)
            loaded(undefined)
            retry((n) => n + 1)
          }}
        >
          重试预览
        </button>
      </div>
    )
  if (failed)
    return (
      <p className="hint" role="status">
        {standalone
          ? '无法预览这份 PDF。请打开原文查看。'
          : '无法预览这份 PDF。文件可能损坏或有密码，仍可下载原件。'}
      </p>
    )
  if (!book)
    return (
      <div className="paper-loading">
        <Busy />
        正在打开 PDF
      </div>
    )
  function jump(n: number) {
    if (!book) return
    if (!Number.isInteger(n) || n < 1 || n > book.numPages) {
      setInput(String(number))
      return
    }
    step(n)
    view.current?.scrollTo(0, 0)
  }
  return (
    <div className="book">
      <div className="paper-tools">
        <Icon label="上一页" disabled={number <= 1} onClick={() => jump(number - 1)}>
          <ChevronLeft />
        </Icon>
        <div className="page-count">
          <input
            aria-label="前往页码"
            inputMode="numeric"
            value={input}
            maxLength={7}
            onFocus={(e) => e.target.select()}
            onChange={(e) => setInput(e.target.value.replace(/\D/g, ''))}
            onBlur={() => jump(Number(input))}
            onKeyDown={(e) => {
              if (e.key === 'Enter') e.currentTarget.blur()
            }}
          />{' '}
          / {book.numPages}
        </div>
        <Icon label="下一页" disabled={number >= book.numPages} onClick={() => jump(number + 1)}>
          <ChevronRight />
        </Icon>
        <Icon
          label={zoom === 1 ? '放大页面' : '适合宽度'}
          onClick={() => enlarge(zoom === 1 ? 1.85 : 1)}
        >
          {zoom === 1 ? <ZoomIn /> : <Shrink />}
        </Icon>
        <Icon
          label="在 PDF 中查找"
          aria-pressed={finding}
          onClick={() => {
            openFind(!finding)
            setTerm('')
          }}
        >
          <Search />
        </Icon>
        <Icon
          label={large ? '还原预览' : '展开预览'}
          className="desktop"
          onClick={() => expand(!large)}
        >
          {large ? <Minimize2 /> : <Expand />}
        </Icon>
      </div>
      {finding && (
        <FindInDocument<number>
          start={1}
          label="查找文档中的文字"
          unit="个匹配页"
          read={async (term, n, signal) => {
            const page = await book.getPage(n)
            const source = await page.getTextContent()
            const text = normalized(source.items.map((i) => ('str' in i ? i.str : '')).join(''))
            if (n !== anchor.current) page.cleanup()
            return {
              hits: !signal.aborted && text.includes(normalized(term)) ? [n] : [],
              next: n < book.numPages ? n + 1 : null,
            }
          }}
          select={(n, q) => {
            setTerm(q)
            if (n) jump(n)
          }}
          close={() => {
            setTerm('')
            openFind(false)
          }}
        />
      )}
      <div className="paper-frame" ref={view}>
        <div className="page-wrap" ref={wrap} data-page={number} />
        {ready !== number && (
          <div className="paper-loading" role="status">
            <Busy />
            正在打开第 {number} 页
          </div>
        )}
      </div>
      {warning && <p className="hint">{warning}</p>}
    </div>
  )
}
