// A local suggestion only. Prefer a real heading or the first substantive clause.
// Never make a new model request merely to name a file.
const acknowledgement =
  /^(?:好的?|好的呢|明白了?|(?:已)?收到|没问题|当然可以|(?:我)?已(?:经)?(?:按.{0,18})?(?:调整|更新|完成|整理|修改|处理)(?:好了?)?|以下是(?:我的)?(?:建议|回答|结果)|ok(?:ay)?|sure|done)$/i
function clean(value: string) {
  return value
    .replace(/\[([^\]\n]{1,170})\]\(https?:\/\/[^)\s]*\)/gi, '$1')
    .replace(/https?:\/\/\S+/gi, '')
    .replace(/[\u0000-\u001f\u202a-\u202e\u2066-\u2069\\/#:<>?*"|\x60]/g, '')
    .replace(/(?:^_+|_+$)/g, '')
    .trim()
}
export function titleFrom(text: string, fallback = '项目笔记') {
  const lines = text.slice(0, 2400).split('\n')
  const heading = lines.find((s) => /^#{1,4}\s+\S/.test(s))
  const candidates = [
    heading || '',
    ...lines.flatMap((line) => line.split(/[。！？，；：]|[.!?](?:\s+|$)/)),
  ]
  const candidate = candidates
    .map(clean)
    .find((s) => s.length > 1 && !acknowledgement.test(s) && /[\p{L}\p{N}]/u.test(s))
  const title = candidate || clean(fallback) || '项目笔记'
  return (
    Array.from(title)
      .slice(0, 25)
      .join('')
      .trim()
      .replace(/[. ]+$/, '') || '项目笔记'
  )
}
