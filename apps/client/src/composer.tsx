import { usePendingUpload } from './project-uploads'
import { useDictation } from './speech'
import { wantsReminder, wantsScheduleList } from './reminder-time'
import { selectedOriginals } from './originals'
import { ongoing, watchWork, controlIntent } from './goal-state'
import { useCallback, useEffect, useLayoutEffect, useRef, useState, type RefObject } from 'react'
import {
  ChevronDown,
  Globe,
  ArrowUp,
  Bookmark,
  BookmarkCheck,
  FileText,
  RotateCcw,
  X,
} from 'lucide-react'
import { QuoteSnippet } from './notes'
import { Photo, referencesPhoto, followsPhoto } from './photos'
import { fileLabels } from './file-labels'
import { useSession } from './workspace'
import { lookup, intensity, modeLabels, type Sent, type Sharing } from './schema'
import { api, checkFiles, describe, uploads, previewDraft } from './api'
import { createPortal } from 'react-dom'
import { Icon, Busy, Problem, useAction, Sheet } from './primitives'
import { FileSelect } from './file-select'

import { planWeb } from './send-web'

function Thumb({ file, label }: { file: File; label: string }) {
  const [img, set] = useState<{ source: File; url: string }>()
  const [shown, open] = useState(false)
  const supported = /^image\/(jpeg|png|webp|gif)$/.test(file.type)
  useEffect(() => {
    if (!supported) return
    let closed = false
    let url = ''
    void Promise.resolve(previewDraft(file))
      .then((data) => {
        if (closed) return
        url = URL.createObjectURL(data)
        set({ source: file, url })
      })
      .catch(() => {
        if (!closed) set(undefined)
      })
    return () => {
      closed = true
      if (url) URL.revokeObjectURL(url)
    }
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
        aria-label={'预览 ' + label}
        onClick={() => open(true)}
        className="thumbnail"
      >
        <img src={img.url} alt="" onError={() => set({ source: file, url: '' })} />
      </button>
      {shown &&
        createPortal(
          <Sheet area="center" close={() => open(false)}>
            <header className="panel-head">
              <h2>{label}</h2>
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
    speech,
    draft,
    thread,
    update,
    clear,
    sending,
    followSent,
    base,
    choice,
    showPicker,
    close,
    panel,
    go,
    offline,
    refresh,
    edit,
    focus,
  } = useSession()
  const { busy, run, error, setError } = useAction()
  const { attachments, references, quote, text } = draft
  const dictate = useDictation(
    scope,
    draft.request,
    text,
    ready && !busy && !space?.archived,
    (text) => {
      update({ text })
      setError('')
    },
    speech.stop,
    notice,
  )
  const chosenSkill = text.match(/^\/skill:(\S{1,64})\s/)
  const prefix = chosenSkill?.[0] || ''
  const rest = text.slice(prefix.length)
  const hasPhoto =
    attachments.some((a) => a.file.type.startsWith('image/')) ||
    references.some((r) => referencesPhoto(thread, r))
  const photoHint =
    lookup(info, choice).model?.images === false &&
    (hasPhoto ||
      (!attachments.length &&
        !references.length &&
        !draft.revises &&
        !quote &&
        followsPhoto(thread, rest)))
  const labels = fileLabels([
    ...attachments.map((a) => a.file.name),
    ...references.map((f) => f.title),
  ])

  const parseOriginals = selectedOriginals(draft, choice, lookup(info, choice).service)
  const strip = useRef<HTMLDivElement>(null)
  const previousFiles = useRef({ scope, count: 0 })
  useLayoutEffect(() => {
    const before = previousFiles.current
    const count = attachments.length + references.length
    if (strip.current && (before.scope !== scope || before.count < count))
      strip.current.scrollLeft = strip.current.scrollWidth
    previousFiles.current = { scope, count }
  }, [scope, attachments.length, references.length])
  const current = useRef(scope)
  current.current = scope
  const composing = useRef(false)
  const [progress, setProgress] = useState('')
  const [drop, showDrop] = useState(false)
  const dragCount = useRef(0)
  const form = useRef<HTMLFormElement>(null)
  const add = useCallback(
    (files: File[]) => {
      if (!ready || busy || space?.archived) return
      const next = attachments.slice()
      for (const file of files) {
        // Two cameras can produce different bytes with identical metadata.
        // Only the server can coalesce matching content digests safely.
        if (!next.some((item) => item.file === file)) next.push({ file, shared: false })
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
  const control =
    (!draft.goal &&
      !draft.revises &&
      !quote &&
      !attachments.length &&
      !references.length &&
      controlIntent(text)) ||
    ''
  const routeControl =
    control &&
    (control === 'resume'
      ? ongoing(thread).some((g) => g.details.progress?.state === 'paused')
      : watchWork(thread).length > 0)
  const incoming = usePendingUpload(space?.kind === 'project' ? space.id : undefined)
  const [waiting, wait] = useState<{
    upload: NonNullable<typeof incoming>
    snapshot: typeof draft
    choice: string
    question: boolean
  }>()
  const destination = JSON.stringify(choice)
  const enabled =
    !!(text.trim() || attachments.length || references.length) &&
    !busy &&
    (!offline || !!routeControl) &&
    ready
  useEffect(() => {
    if (!waiting) return
    if (
      waiting.snapshot !== draft ||
      waiting.choice !== destination ||
      waiting.upload.space !== scope ||
      !enabled
    ) {
      wait(undefined)
      return
    }
    if (waiting.upload === incoming && incoming.controller && !incoming.controller.signal.aborted)
      return
    wait(undefined)
    if (incoming || waiting.upload.files.length) {
      notice('资料未全部保存，问题已留在草稿。')
      return
    }
    // Re-evaluate the selected receiver and the normal permission prompts.
    send(false, 'once', waiting.question, true)
  })
  function send(
    allow = false,
    sharing: Sharing = 'once',
    asQuestion = false,
    withoutWaiting = false,
  ) {
    if (!ready || !enabled || scope !== current.current) return
    if (!allow && !asQuestion && control && routeControl) {
      const keep = control === 'guide' || (control === 'pause' && text.length > 7)
      panel({
        view: 'ongoing',
        purpose: control,
        control: { text, request: draft.request },
        instead:
          keep && !offline
            ? () => {
                close()
                send(false, 'once', true)
              }
            : undefined,
      })
      if (!keep) update({ text: '' })
      return
    }
    if (offline) return
    if (
      !allow &&
      !asQuestion &&
      !draft.goal &&
      !draft.revises &&
      !quote &&
      !attachments.length &&
      !references.length &&
      wantsScheduleList(text)
    ) {
      panel({ view: 'reminders' })
      update({ text: '' })
      return
    }
    if (
      !allow &&
      !asQuestion &&
      !draft.goal &&
      !draft.revises &&
      !quote &&
      !attachments.length &&
      !references.length &&
      wantsReminder(text)
    ) {
      panel({
        view: 'reminder',
        control: { request: draft.request, text },
        instead: () => {
          close()
          send(false, 'once', true)
        },
      })
      return
    }
    if (!allow && !withoutWaiting && incoming) {
      if (incoming.controller && !incoming.controller.signal.aborted) {
        wait({ upload: incoming, snapshot: draft, choice: destination, question: asQuestion })
      } else {
        panel({ view: 'files', global: false })
        notice('资料还没传完。可以继续上传，也可以先发送问题。')
      }
      return
    }
    const workerService = draft.worker
      ? info.services.find((s) => s.id === draft.worker?.service)
      : undefined
    const foreign = !!workerService && workerService.id !== choice.service
    if (draft.worker) {
      const { model } = lookup(info, choice)
      const worker = workerService?.models.find((m) => m.id === draft.worker?.model)
      if (!worker || (!foreign && worker.id === model?.id && !choice.team)) {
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
      panel({ view: info.services.some((s) => s.models.length) ? 'settings' : 'connect' })
      return
    }
    if (
      !allow &&
      (foreign ||
        (base.service &&
          base.service !== choice.service &&
          !space?.access?.includes(choice.service)))
    ) {
      panel({
        view: 'permission',
        choice,
        worker: foreign ? draft.worker : undefined,
        proceed: (value) => send(true, value),
      })
      return
    }
    void run(async () => {
      const web = planWeb(
        text,
        choice,
        info,
        !!(attachments.length || references.length || quote),
        !!draft.choice,
        thread?.messages,
        sharing === 'single',
      )
      sending.add(scope)
      try {
        const files = await uploads(attachments, true, setProgress)
        const sent = await api<Sent>({
          op: 'send',
          input: {
            request: draft.request,
            ...web,
            space: scope || null,
            text,
            choice,
            uploads: files,
            parse_originals: parseOriginals,
            references,
            revises: draft.revises,
            skill_ref: chosenSkill ? draft.skill_ref : undefined,
            quote,
            ...(draft.quote_from ? { quote_from: draft.quote_from } : {}),
            allow_service: allow && base.service !== choice.service,
            message_only: sharing === 'single',
            ...(sharing === 'remember' ? { remember_service: space?.revision } : {}),
            ...(draft.goal ? { goal: draft.goal } : draft.solo ? { solo: true } : {}),
            ...(draft.worker ? { worker: draft.worker } : {}),
            ...(allow && foreign && draft.worker
              ? {
                  worker_access: {
                    service: workerService,
                    model: draft.worker.model,
                    message_only: sharing === 'single',
                  },
                }
              : {}),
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
        setProgress('')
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
        {incoming && (
          <div className="reference upload-reference">
            <button type="button" onClick={() => panel({ view: 'files', global: false })}>
              {waiting
                ? '资料存好后发送'
                : incoming.controller
                  ? '项目资料上传中'
                  : '项目资料未传完'}
              {incoming.total > 1 &&
                ' · ' + (incoming.total - incoming.files.length) + '/' + incoming.total}
            </button>
            {waiting ? (
              <Icon label="取消等待发送" onClick={() => wait(undefined)}>
                <X />
              </Icon>
            ) : (
              enabled && (
                <button type="button" onClick={() => send(false, 'once', false, true)}>
                  先发送
                </button>
              )
            )}
          </div>
        )}
        {busy && progress && (
          <p className="hint" role="status">
            {progress}
          </p>
        )}
        {drop && <div className="drop-zone">松开以添加附件</div>}
        {draft.revises && (
          <div className="reference">
            <span>重新编辑问题</span>
            <Icon
              label="取消重新编辑"
              onClick={() =>
                update({
                  text: '',
                  quote: '',
                  quote_from: undefined,
                  references: [],
                  revises: undefined,
                  choice: null,
                })
              }
            >
              <X />
            </Icon>
          </div>
        )}
        {quote && (
          <div className="reference">
            <QuoteSnippet text={quote} from={draft.quote_from} draft />
            <Icon label="取消引用回答" onClick={() => update({ quote: '', quote_from: undefined })}>
              <X />
            </Icon>
          </div>
        )}
        {(!!references.length || !!attachments.length) && (
          <div className="attachments" ref={strip}>
            {attachments.map(({ file, shared }, i) => (
              <div className="attachment" key={i}>
                <Thumb file={file} label={labels[i]} />
                <span>{labels[i]}</span>
                {space?.kind === 'project' && (
                  <Icon
                    label={(shared ? '仅作为附件 ' : '同时存入项目资料 ') + labels[i]}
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
                  label={'移除 ' + labels[i]}
                  onClick={() => update({ attachments: attachments.filter((_, j) => i !== j) })}
                >
                  <X />
                </Icon>
              </div>
            ))}
            {references.map((reference, i) => (
              <div className="attachment" key={reference.id + ':' + reference.version}>
                <button
                  type="button"
                  className="check-file"
                  aria-label={
                    '核对引用 ' +
                    labels[attachments.length + i] +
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
                  {referencesPhoto(thread, reference) ? (
                    <Photo id={reference.id} version={reference.version} />
                  ) : (
                    <FileText />
                  )}
                  <span>{labels[attachments.length + i]}</span>
                  {reference.page && <small>第 {reference.page} 页</small>}
                </button>
                <Icon
                  label="取消引用资料"
                  onClick={() => update({ references: references.filter((_, n) => i !== n) })}
                >
                  <X />
                </Icon>
              </div>
            ))}
          </div>
        )}
        {parseOriginals && (
          <div className="photo-hint">
            <button type="button" onClick={() => showPicker('message')}>
              将交给服务解析 {parseOriginals.uploads.length + parseOriginals.references.length}{' '}
              份原件
            </button>
          </div>
        )}
        {photoHint && (
          <div className="photo-hint" role="status">
            {hasPhoto ? '当前模型看不到图片' : '当前模型看不到之前的图片'}
            {info.services.some((s) => s.models.some((m) => m.images)) && (
              <button type="button" onClick={() => showPicker('photo')}>
                换模型
              </button>
            )}
          </div>
        )}
        <Problem text={error} />
        {(chosenSkill || text === '/') && (
          <div className="skill-chip">
            <button
              type="button"
              className="quiet"
              onClick={() => panel({ view: 'skills', space: space?.id, choose: true })}
            >
              {chosenSkill ? '技能 · ' + chosenSkill[1] : '选择技能'}
            </button>
            {chosenSkill && (
              <Icon label="本次不用技能" onClick={() => update({ text: rest })}>
                <X />
              </Icon>
            )}
          </div>
        )}
        <textarea
          ref={input}
          rows={1}
          value={rest}
          readOnly={!ready || busy}
          aria-label="发送消息"
          placeholder="发送消息…"
          maxLength={20000 - prefix.length}
          spellCheck={false}
          onChange={(e) => {
            if (error) setError('')
            update({ text: prefix + e.target.value })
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
          <FileSelect onFiles={add} dictate={dictate} />
          <ModelButton />
          <Icon label="发送" type="submit" disabled={!enabled || !!waiting} className="send">
            <span>{busy ? <Busy /> : <ArrowUp />}</span>
          </Icon>
        </div>
      </form>
    </div>
  )
}

function ModelButton() {
  const { choice, info, showPicker, ready, draft } = useSession()
  const { model, service } = lookup(info, choice)
  return (
    <button
      type="button"
      aria-label="选择本条消息的模型和联网"
      disabled={!ready}
      className="compact-model"
      onClick={() => showPicker('message')}
    >
      <span>
        {draft.goal ? '持续推进 · ' : ''}
        {service?.api === 'chatgpt' ? 'ChatGPT · ' : ''}
        {model?.name || (choice.model ? '切换模型' : '选择模型')}
        {choice.effort ? ' · ' + (intensity[choice.effort] || choice.effort) : ''}
      </span>
      <strong className={'net-label ' + (choice.web === 'off' ? '' : 'enabled')}>
        <Globe />
        {modeLabels[choice.web]}
      </strong>
      <ChevronDown />
    </button>
  )
}
