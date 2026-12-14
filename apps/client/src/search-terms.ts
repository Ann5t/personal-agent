// Only consider the text typed for this turn. Never infer a public query from
// a quoted message, attachment, project, conversation history or clipboard.
const request = /^(?:请你|请问|请|能否|可以|麻烦|帮忙|帮我|上网|联网|多查几家|看看|\s)+/
const lookup =
  /^(?:搜索(?:一下|下)?|检索|查询|查找|查一下|查下|查查|搜一下|搜下|搜搜|搜(?!狗|狐)|查(?!理|尔|阅|看)|search(?: for)?\s+)[：:\s]*/i
const formatOnly =
  /^(?:按.{1,10}(?:顺序|排序|排列|整理)|(?:只要|给出|附上|带上|列出|列一下)(?:链接|来源|原文|出处|要点)|(?:用|以)(?:表格|中文|英文|列表)(?:回答|整理|列出|展示)?|简短一点|分点总结)$/
const privateText =
  /[\/\\@#=:：\u0000-\u001f]|sk-|ghp_|github_pat_|bearer\s|api[_ -]?key|password|token\s*[=:]|密码|密钥|口令|验证码|私人|隐私|住址|姓名|学号|身份证|电话|联系人|账号|银行卡|仅我知道|(?:\d[ -]*){7}|[a-z0-9_-]{32}/i

export function searchTerms(text: string): string {
  const parts = text
    .trim()
    .split(/[，,。；;？！?!\r\n]+/)
    .map((s) => s.trim().replace(request, ''))
    .filter(Boolean)
  // A specific search request can be separated from a private preamble.
  // Never send the whole draft as a fallback if this selection is unsafe.
  const explicit = parts.findIndex((part) => lookup.test(part))
  const target =
    explicit >= 0
      ? parts[explicit]
      : parts.slice(1).every((part) => formatOnly.test(part))
        ? parts[0]
        : ''
  if (!target) return ''
  let terms = target.replace(lookup, '').trim()
  if (explicit >= 0 && /^(?:原文|资料|一下)?$/.test(terms)) {
    const subject = parts[explicit + 1]
    if (!subject || formatOnly.test(subject)) return ''
    terms = subject.replace(lookup, '').trim()
  }
  terms = terms.replace(/[吗呢吧]+$/, '').trim()
  if (!terms || [...terms].length > 120 || privateText.test(terms)) return ''
  return terms
}

// Follow-ups about the user's own material should not be copied to search
// services. An explicit, separate public lookup still works with attachments.
export function withoutSearch(text: string, attached: boolean, fileContext = false) {
  const words = text.trim()
  if (
    /(?:不要|不用|别|无需|不需要|不必|禁止|不)(?:再)?(?:联网|上网|搜索|检索|多查|多搜|查多家|访问|打开链接|查网页|查网络)|仅本地|只看附件|离线回答|(?:no|without) (?:web|search)|offline only/i.test(
      words,
    )
  )
    return true
  const online =
    /(?:上网|联网|官网|网上|多查几家|多搜几家|多找几个来源|查多个来源|交叉搜索|多源搜索|搜多家|check (?:several|more|multiple) sources|全网|搜索引擎|search (?:online|the web)|look up)/i.test(
      words,
    )
  const topic =
    /附件|(?:前面|前边|先前|之前|刚才|上次|早先)(?:我|给你|还|已经|曾经)*(?:发|传|拍|给)|我上传|我发的|我之前发|我刚才|传给你|我给|我拍|这(?:张|个文件|份|幅|次上传)|那(?:张|个文件|份)|第\s*[一二三四五六七八九十\d]+\s*(?:张|份|个文件|个附件|页)|图\s*[一二三四五六七八九十\d]+|(?:first|second|third|fourth|fifth|sixth|seventh|eighth|ninth|tenth|eleventh|twelfth)\s+(?:file|picture|photo|image|upload|attachment|document|screenshot)|原句|原话|完整原文|[上下]一?页|项目(?:资料|文件)|这本书|刚才的|原文件|刚上传|上面那|前一条|上次聊|上次提到|之前提到|my (?:attachment|file|picture)|the (?:attached|uploaded)|previous (?:file|photo|message)/i.test(
      words,
    )
  const explicit = words.split(/[，,。；;？！?!\r\n]+/).some((s) => {
    const subject = s.trim().replace(request, '')
    return (
      /^(?:搜索(?:一下|下)?|搜搜|搜一下|查一下|检索|search(?: for)?\s+)/i.test(subject) &&
      !/附件|我发的|我上传|这张|那张|这份|这个文件|项目资料|聊天记录|历史|上次/.test(subject)
    )
  })
  if (online || explicit || /https?:\/\//i.test(words)) return false
  // A question about the last attachment is not a public search request. Keep
  // the selected search mode available for a new topic or an explicit lookup.
  if (
    fileContext &&
    !/换个话题|新话题|另一个问题|今日.{0,15}(?:资讯|新闻|天气)|今天的新闻|实时行情|最新(?:资讯|新闻)|weather today|latest news|new topic/i.test(
      words,
    )
  )
    return true
  return (
    attached ||
    topic ||
    /^(?:接着|继续|重来|再来|再试|换个说法|展开说|第二个|为什么[呢吗？?]*$|然后呢|总结一下|刚刚|你说的|再看一下|上面|刚才|why\??$|go on\b|continue\b)/i.test(
      words,
    )
  )
}
