import { lookup, type Choice, type Message, type Overview } from './schema'
import { searchTerms, withoutSearch } from './search-terms'
import { searchable } from './web-sources'

// Natural-language expansion only applies to the current message. An explicit
// picker choice and any negative instruction take precedence.
const expand =
  /(?:^|[，。！？、,;；\s])(?:请|再|麻烦|可以|帮我|能不能|帮忙|顺便|也|你|上网|联网)*(?:多查几家|多搜几家|多找几个来源|查多个来源|交叉搜索|多源搜索|搜多家|check (?:several|more|multiple) sources)/i
const justMore =
  /^(?:请|再|麻烦|可以|帮我|能不能|帮忙|顺便|也|你|上网|联网|\s)*(?:多查几家|多搜几家|多找几个来源|查多个来源|交叉搜索|多源搜索|搜多家|check (?:several|more|multiple) sources)(?:吧|呢|看看|[。！？.!?\s])*$/i

export function planWeb(
  text: string,
  choice: Choice,
  info: Overview,
  files: boolean,
  explicit = false,
  messages?: Message[],
  single = false,
) {
  const offset_minutes = -new Date().getTimezoneOffset()
  const offline = { no_search: choice.web !== 'off' }
  const words = text.trim().replace(/^\/skill:\S+(?:\s+|$)/, '')
  const earlier = messages?.[messages.length - 1]
  const fileContext =
    !single &&
    !!earlier &&
    (earlier.details.files?.some((f) => !!f.id) ||
      earlier.details.citations?.some((c) => !!c.id && !c.url))
  if (withoutSearch(words, files, fileContext)) return offline
  const wider = expand.test(words)
  const direct =
    /https?:\/\//i.test(words) &&
    /(?:阅读|浏览|核对|读一|打开|看看|看下|分析|查看|访问|读这|链接|对比|对照|总结|解读|翻译|原文|read\b|open\b|summari[sz]e\b|review\b|compare\b|^https?:)/i.test(
      words,
    )
  const multiple = choice.web === 'multiple'
  if (!multiple && (!wider || explicit))
    return { no_search: false, ...(choice.web !== 'off' ? { offset_minutes } : {}) }
  const native = lookup(info, choice).model?.native_search
  const available = info.services.filter(
    (s) => searchable(s) && (!native || s.id !== choice.service),
  )
  const ids = choice.sources
  if (
    multiple &&
    (!ids.length || ids.some((id) => !info.services.some((s) => s.id === id && searchable(s))))
  )
    throw new Error('搜索来源已变动，请重新选择联网范围。')
  const previous =
    justMore.test(words) && !single && earlier?.role === 'assistant' && earlier.details.public_query
      ? earlier.details
      : undefined
  let more_sources: string[] | undefined
  if (wider && !explicit) {
    const seen = previous?.checks?.filter((c) => !c.native && !c.error).map((c) => c.source) || []
    const unique = new Set<string>()
    more_sources = available
      .filter((s) => {
        const key = s.api + '\n' + s.endpoint
        if (unique.has(key) || seen.includes(s.id)) return false
        unique.add(key)
        return true
      })
      .slice(0, 6)
      .map((s) => s.id)
    if (!more_sources.length) {
      // The previous public results are already in this conversation.
      if (previous && seen.length) return offline
      if (!multiple) throw new Error('还没有独立搜索来源，请先在搜索设置里接入。')
      more_sources = undefined
    }
  }
  if (direct)
    return {
      no_search: false,
      read_links: true,
      offset_minutes,
      ...(more_sources ? { more_sources } : {}),
    }
  const subject = wider ? words.replace(expand, '，').replace(/^[，,。:：\s]+/, '') : words
  const public_query = previous?.public_query || (justMore.test(words) ? '' : searchTerms(subject))
  if (!public_query)
    throw new Error('没有提取到可公开的检索词。可以单独写一句“搜索…”或切换联网方式。')
  return {
    no_search: false,
    public_query,
    offset_minutes,
    ...(more_sources ? { more_sources } : {}),
  }
}
