import { useCallback, useLayoutEffect, useRef, useState } from 'react'
import { newRequest, type Message } from './schema'
import type { Notice } from './workspace'

type Receive = (status: string, value: string) => void
// A result belongs to the pending request, never to whichever input has focus.
let pending: { id: string; receive: Receive } | undefined
window.speechResult = ([id, status, value]) => {
  if (pending?.id !== id) return
  const { receive } = pending
  pending = undefined
  receive(status, value)
}

export function useDictation(
  scope: string,
  request: string,
  text: string,
  enabled: boolean,
  append: (value: string) => void,
  stop: () => void,
  notice: Notice,
) {
  const last = useRef('')
  useLayoutEffect(
    () => () => {
      if (pending?.id === last.current) pending = undefined
      last.current = ''
    },
    [scope, request, text, enabled],
  )
  if (!enabled || !window.PersonalAgent?.dictate) return
  return () => {
    stop()
    const id = newRequest()
    last.current = id
    const fail = () => notice('系统未识别到语音，草稿没有改变。')
    pending = {
      id,
      receive: (status, value) => {
        if (status === 'cancelled') return
        if (status !== 'dictated' || !value.trim()) return fail()
        const result = text + (text && !/\s$/.test(text) ? ' ' : '') + value.trim()
        if (result.length > 20000) return notice('草稿放不下这段语音，请分段输入。')
        append(result)
      },
    }
    try {
      window.PersonalAgent!.dictate!(id)
    } catch {
      pending = undefined
      fail()
    }
  }
}

function prepare(source: string) {
  // Skip link targets, code fences and formatting without requesting any URLs.
  const text = source
    .replace(/^(?: {0,3})(?:~{3,}|`{3,})[^\n]*\n[\s\S]*?^ {0,3}(?:~{3,}|`{3,})\s*$/gm, ' ')
    .replace(/!?\[([^\]\n]{1,1024})\]\([^\n)]{1,8192}\)/g, '$1')
    .replace(/https?:\/\/\S+/gi, ' ')
    .replace(/^[#>\s*-]+/gm, '')
    .replace(/[*`]/g, '')
    .trim()
  const chunks: string[] = []
  const language: 'zh' | 'en' = /[\u3400-\u9fff]/.test(text) ? 'zh' : 'en'
  let part = ''
  for (const char of text) {
    part += char
    if ((part.length >= 100 && /[!?.\s，。！；？]/.test(char)) || part.length >= 200) {
      if (part.trim()) chunks.push(part.trim())
      part = ''
    }
  }
  if (part.trim()) chunks.push(part.trim())
  return { language, chunks }
}

export function canRead() {
  try {
    if (window.PersonalAgent) return !!window.PersonalAgent.hasReader?.()
    return typeof SpeechSynthesisUtterance !== 'undefined' && !!window.speechSynthesis
  } catch {
    return false
  }
}

export function useSpeech(scope: string, notice: Notice) {
  const [speaking, setSpeaking] = useState('')
  const cancel = useRef<(() => void) | undefined>(undefined)
  const stop = useCallback(() => {
    cancel.current?.()
    cancel.current = undefined
    setSpeaking('')
  }, [])
  useLayoutEffect(() => {
    const hide = () => {
      if (document.hidden) stop()
    }
    document.addEventListener('visibilitychange', hide)
    return () => {
      document.removeEventListener('visibilitychange', hide)
      stop()
    }
  }, [scope, stop])
  const read = (message: Message) => {
    stop()
    if (message.id === speaking) return
    const { language, chunks } = prepare(message.body)
    if (!chunks.length) return notice('这条回复没有适合朗读的正文。')
    const mobile = window.PersonalAgent
    const desktop = mobile ? undefined : window.speechSynthesis
    let active = true
    let at = 0,
      id = ''
    let timer: ReturnType<typeof setTimeout>
    let voice: SpeechSynthesisVoice | undefined
    let utterance: SpeechSynthesisUtterance | undefined
    const fail = () => {
      if (!active) return
      stop()
      notice('本机朗读不可用，请检查系统离线语音包。')
    }
    function advance(ok: boolean) {
      if (!active) return
      clearTimeout(timer)
      if (!ok) return fail()
      if (at >= chunks.length) return stop()
      id = newRequest()
      const serial = id
      const chunk = chunks[at++]
      timer = setTimeout(fail, 90_000)
      try {
        if (mobile?.readAloud) {
          pending = { id, receive: (status) => advance(status === 'done') }
          mobile.readAloud(id, chunk, language)
        } else if (desktop && voice) {
          const item = new SpeechSynthesisUtterance(chunk)
          item.lang = voice.lang
          item.voice = voice
          item.onend = () => {
            if (id === serial) advance(true)
          }
          item.onerror = () => {
            if (id === serial) fail()
          }
          utterance = item
          desktop.speak(item)
        } else fail()
      } catch {
        fail()
      }
    }
    function choose() {
      if (!active || !desktop || voice) return
      try {
        const voices = desktop.getVoices()
        if (!voices.length) return
        voice = voices.find(
          (v) => v.localService === true && v.lang.toLowerCase().split(/[-_]/)[0] === language,
        )
        desktop.removeEventListener('voiceschanged', choose)
        advance(!!voice)
      } catch {
        fail()
      }
    }
    cancel.current = () => {
      active = false
      clearTimeout(timer)
      if (pending?.id === id) pending = undefined
      desktop?.removeEventListener('voiceschanged', choose)
      if (utterance) desktop?.cancel()
      mobile?.stopReading?.()
    }
    setSpeaking(message.id)
    if (desktop) {
      timer = setTimeout(fail, 2500)
      desktop.addEventListener('voiceschanged', choose)
      choose()
    } else advance(true)
  }
  return { speaking, stop, read }
}
