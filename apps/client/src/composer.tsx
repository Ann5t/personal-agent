import { ongoing, controlIntent } from './goal-state'
import { useCallback, useEffect, useLayoutEffect, useRef, useState, type RefObject } from 'react'
import { ArrowUp, Bookmark, BookmarkCheck, FileText, RotateCcw, X } from 'lucide-react'
import { QuoteSnippet } from './notes'
import { useSession } from './workspace'
import { canConfigure, lookup, type Sent } from './schema'
import { api, checkFiles, describe, uploads } from './api'
import { createPortal } from 'react-dom'
import { Icon, Busy, Problem, useAction, Sheet } from './primitives'
import { FileSelect } from './file-select'
import { ModelButton } from './models'

function Thumb({ file }: { file: File }) {
  const [img, set] = useState<{ source: File; url: string }>()
  const [shown, open] = useState(false)
  const supported = /^image\/(jpeg|png|webp|gif)$/.test(file.type)
  useEffect(() => {
    if (!supported) return
    const url = URL.createObjectURL(file)
    set({ source: file, url })
    return () => URL.revokeObjectURL(url)
  }, [file, supported])
  if (!supported) return <FileText />
  if (img?.source !== file || !img.url)
    return (
      <span className="thumbnail" aria-hidden>
        <FileText />
      </span>
    )
  return (
    <>
      <button
        type="button"
        aria-label={'预览 ' + file.name}
        onClick={() => open(true)}
        className="thumbnail"
      >
        <img src={img.url} alt="" onError={() => set({ source: file, url: '' })} />
      </button>
      {shown &&
        createPortal(
          <Sheet area="center" close={() => open(false)}>
            <header className="panel-head">
              <h2>{file.name}</h2>
              <Icon label="关闭预览" data-menu-cancel onClick={() => open(false)}>
                <X />
              </Icon>
            </header>
            <div className="panel-scroll">
              <img className="preview" src={img.url} alt={file.name} />
            </div>
          </Sheet>,
          document.body,
        )}
    </>
  )
}

export function Composer({
  input,
  scope,
}: {
  input: RefObject<HTMLTextAreaElement | null>
  scope: string
}) {
  const {
    info,
    space,
    ready,
    notice,
    draft,
    thread,
    update,
    clear,
    sending,
    followSent,
    base,
    choice,
    showPicker,
    panel,
    go,
    offline,
    refresh,
    edit,
    focus,
  } = useSession()
  const { busy, run, error, setError } = useAction()
  const { attachments, reference, quote, text } = draft
  const hasPhoto =
    attachments.some((a) => a.file.type.startsWith('image/')) ||
    (reference && thread?.files.some((f) => f.id === reference.id && f.mime.startsWith('image/')))
  const photoHint = hasPhoto && lookup(info, choice).model?.images === false
  const strip = useRef<HTMLDivElement>(null)
  const previousFiles = useRef({ scope, count: 0 })
  useLayoutEffect(() => {
    const before = previousFiles.current
    if (strip.current && (before.scope !== scope || before.count < attachments.length))
      strip.current.scrollLeft = strip.current.scrollWidth
    previousFiles.current = { scope, count: attachments.length }
  }, [scope, attachments.length])
  const current = useRef(scope)
  current.current = scope
  const composing = useRef(false)
  const [drop, showDrop] = useState(false)
  const dragCount = useRef(0)
  const form = useRef<HTMLFormElement>(null)
  const add = useCallback(
    (files: File[]) => {
      if (!ready || busy || space?.archived) return
      const next = attachments.slice()
      for (const file of files) {
        if (
          !next.some(
            (x) =>
              x.file.name === file.name &&
              x.file.size === file.size &&
              x.file.lastModified === file.lastModified,
          )
        )
          next.push({ file, shared: false })
      }
      try {
        checkFiles(next)
        if (next.length === attachments.length) {
          notice('已经添加过了')
          return
        }
        void uploads(next, false).catch((e) => notice(describe(e)))
        setError('')
        update({ attachments: next })
      } catch (e) {
        notice(describe(e))
      }
    },
    [ready, busy, space?.archived, attachments, notice, update],
  )
  useEffect(() => {
    const hasFiles = (e: DragEvent) => e.dataTransfer?.types.includes('Files')
    const enter = (e: DragEvent) => {
      if (hasFiles(e)) {
        e.preventDefault()
        dragCount.current++
        showDrop(true)
      }
    }
    const leave = (e: DragEvent) => {
      if (hasFiles(e) && --dragCount.current <= 0) {
        dragCount.current = 0
        showDrop(false)
      }
    }
    const over = (e: DragEvent) => {
      if (hasFiles(e)) e.preventDefault()
    }
    const done = (e: DragEvent) => {
      if (!hasFiles(e)) return
      e.preventDefault()
      showDrop(false)
      dragCount.current = 0
      if (document.querySelector('.layer:not([hidden]).center')) return
      add(Array.from(e.dataTransfer?.files || []))
    }
    window.addEventListener('dragenter', enter)
    window.addEventListener('dragleave', leave)
    window.addEventListener('dragover', over)
    window.addEventListener('drop', done)
    return () => {
      window.removeEventListener('dragenter', enter)
      window.removeEventListener('dragleave', leave)
      window.removeEventListener('dragover', over)
      window.removeEventListener('drop', done)
    }
  }, [add])
  useEffect(() => {
    setError('')
  }, [scope])
  useLayoutEffect(() => {
    const el = input.current
    if (!el) return
    const grow = () => {
      el.style.height = '0'
      el.style.height =
        Math.min(el.scrollHeight, Math.max(70, Math.min(204, innerHeight * 0.28))) + 'px'
    }
    grow()
    window.addEventListener('resize', grow)
    return () => window.removeEventListener('resize', grow)
  }, [input, text, ready])
  const enabled = !!(text.trim() || attachments.length) && !busy && !offline && ready
  function send(allow = false, publicQuery = '') {
    if (!ready || !enabled || scope !== current.current) return
    const intent = controlIntent(text)
    if (
      !allow &&
      intent &&
      !attachments.length &&
      !reference &&
      !quote &&
      !draft.goal &&
      (ongoing(thread).length ||
        thread?.runs?.some((r) => r.stage === 'waiting' || r.stage === 'running'))
    ) {
      panel({ view: 'ongoing', purpose: intent })
      update({ text: '' })
      return
    }
    if (draft.goal && !info.continuous) {
      notice('请先升级主服务，或在模型选择里关闭持续推进。')
      return
    }
    if (draft.goal && draft.worker) {
      const { service, model } = lookup(info, choice)
      const worker = service?.models.find((m) => m.id === draft.worker?.model)
      if (
        !info.worker_models ||
        !worker ||
        worker.id === model?.id ||
        draft.worker.service !== service?.id
      ) {
        showPicker('message')
        notice('请重新选择分工模型，或沿用当前模型。')
        return
      }
      if (hasPhoto && model?.images && !worker.images) {
        showPicker('message')
        notice('请为分工选择能看图的模型。')
        return
      }
    }
    if (!lookup(info, choice).model) {
      if (!canConfigure(info) && !info.services.some((s) => s.models.length)) {
        notice('请在主服务或管理设备上接入模型。')
        return
      }
      panel({ view: info.services.some((s) => s.models.length) ? 'settings' : 'connect' })
      return
    }
    if (
      !allow &&
      ((base.service && base.service !== choice.service) || choice.web === 'multiple')
    ) {
      panel({ view: 'permission', choice, proceed: (terms) => send(true, terms) })
      return
    }
    void run(async () => {
      sending.add(scope)
      try {
        const files = await uploads(attachments)
        const sent = await api<Sent>({
          op: 'send',
          input: {
            request: draft.request,
            space: scope || null,
            text,
            choice,
            uploads: files,
            reference,
            quote,
            ...(draft.quote_from ? { quote_from: draft.quote_from } : {}),
            allow_service: allow && base.service !== choice.service,
            ...(draft.goal ? { goal: draft.goal } : {}),
            ...(draft.goal && draft.worker ? { worker: draft.worker } : {}),
            ...(publicQuery ? { public_query: publicQuery } : {}),
          },
        })
        clear(scope)
        if (scope !== current.current) return
        if (!scope) go(sent.space)
        else {
          followSent.current = sent.answer
          await refresh()
        }
        if (info.platform !== 'android') focus()
      } finally {
        sending.delete(scope)
      }
    })
  }
  if (space?.archived)
    return (
      <div className="archived">
        <span>已归档</span>
        <button
          className="quiet"
          onClick={() =>
            run(async () => {
              await edit('archive', { archived: false })
            })
          }
        >
          <RotateCcw />
          恢复对话
        </button>
        <Problem text={error} />
      </div>
    )
  return (
    <div className="composer-wrap">
      <form
        ref={form}
        className={'composer' + (drop ? ' drop' : '')}
        onSubmit={(e) => {
          e.preventDefault()
          send()
        }}
      >
        {drop && <div className="drop-zone">松开以添加附件</div>}
        {quote && (
          <div className="reference">
            <QuoteSnippet text={quote} from={draft.quote_from} draft />
            <Icon label="取消引用回答" onClick={() => update({ quote: '', quote_from: undefined })}>
              <X />
            </Icon>
          </div>
        )}
        {(reference || !!attachments.length) && (
          <div className="attachments" ref={strip}>
            {reference && (
              <div className="attachment">
                <button
                  type="button"
                  className="check-file"
                  aria-label={
                    '核对引用 ' +
                    reference.title +
                    (reference.page ? ' 第 ' + reference.page + ' 页' : '')
                  }
                  onClick={() =>
                    panel({
                      view: 'file',
                      id: reference.id,
                      version: reference.version,
                      page: reference.page,
                    })
                  }
                >
                  <FileText />
                  <span>{reference.title}</span>
                  {reference.page && <small>第 {reference.page} 页</small>}
                </button>
                <Icon label="取消引用资料" onClick={() => update({ reference: null })}>
                  <X />
                </Icon>
              </div>
            )}
            {attachments.map(({ file, shared }, i) => (
              <div className="attachment" key={i}>
                <Thumb file={file} />
                <span>{file.name}</span>
                {space?.kind === 'project' && (
                  <Icon
                    label={(shared ? '仅作为附件 ' : '同时存入项目资料 ') + file.name}
                    aria-pressed={shared}
                    onClick={() => {
                      update({
                        attachments: attachments.map((a, j) =>
                          i === j ? { ...a, shared: !a.shared } : a,
                        ),
                      })
                      notice(shared ? '仅用于这条对话' : '发送时一并存入项目资料')
                    }}
                  >
                    {shared ? <BookmarkCheck /> : <Bookmark />}
                  </Icon>
                )}
                <Icon
                  label={'移除 ' + file.name}
                  onClick={() => update({ attachments: attachments.filter((_, j) => i !== j) })}
                >
                  <X />
                </Icon>
              </div>
            ))}
          </div>
        )}
        {photoHint && (
          <div className="photo-hint" role="status">
            当前模型看不到图片
            {info.services.some((s) => s.models.some((m) => m.images)) && (
              <button type="button" onClick={() => showPicker('photo')}>
                换模型
              </button>
            )}
          </div>
        )}
        <Problem text={error} />
        <textarea
          ref={input}
          rows={1}
          value={text}
          readOnly={!ready || busy}
          aria-label="发送消息"
          placeholder="发送消息…"
          maxLength={20000}
          spellCheck={false}
          onChange={(e) => {
            if (error) setError('')
            update({ text: e.target.value })
          }}
          onCompositionStart={() => {
            composing.current = true
          }}
          onCompositionEnd={() => {
            composing.current = false
          }}
          onPaste={(e) => {
            if (e.clipboardData.files.length) {
              e.preventDefault()
              add(Array.from(e.clipboardData.files))
            }
          }}
          onKeyDown={(e) => {
            if (
              e.key !== 'Enter' ||
              e.shiftKey ||
              e.nativeEvent.isComposing ||
              e.keyCode === 229 ||
              composing.current
            )
              return
            if (
              !e.ctrlKey &&
              !e.metaKey &&
              (info.platform === 'android' || matchMedia('(pointer: coarse)').matches)
            )
              return
            e.preventDefault()
            send()
          }}
        />
        <div className="composer-actions">
          <FileSelect onFiles={add} />
          <ModelButton />
          <Icon label="发送" type="submit" disabled={!enabled} className="send">
            <span>{busy ? <Busy /> : <ArrowUp />}</span>
          </Icon>
        </div>
      </form>
    </div>
  )
}
