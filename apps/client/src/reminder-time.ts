import type { Brief } from './brief'
export type Repeat = 'once' | 'daily' | 'weekdays' | 'weekly' | 'monthly'
export type Timing = {
  brief?: Brief
  title: string
  due: number
  offset_minutes: number
  repeat: Repeat
}
export type Reminder = {
  id: string
  space: string
  anchor: string
  timing: Timing
  paused: boolean
  running?: boolean
  done: boolean
  revision: number
}
export const repeats: Record<Repeat, string> = {
  once: '仅一次',
  daily: '每天',
  weekdays: '周一至周五',
  weekly: '每周',
  monthly: '每月',
}

const pad = (n: number) => String(n).padStart(2, '0')
export const zone = (mins: number) =>
  'UTC' +
  (mins >= 0 ? '+' : '-') +
  pad(Math.floor(Math.abs(mins) / 60)) +
  ':' +
  pad(Math.abs(mins) % 60)
export function localTime(due: number, offset: number) {
  if (!due) return ''
  return new Date(due + offset * 60000).toISOString().slice(0, 16)
}
export function datetime(raw: string, offset: number) {
  const parsed = Date.parse(raw + 'Z')
  if (!Number.isFinite(parsed)) return 0
  const due = parsed - offset * 60000
  return localTime(due, offset) === raw ? due : 0
}
export function display(t: Timing) {
  return localTime(t.due, t.offset_minutes).replace('T', ' ') + ' · ' + repeats[t.repeat]
}

function digits(s: string) {
  const normalized = s
    .replace(/两/g, '二')
    .replace(/[零〇一二三四五六七八九]/g, (v) =>
      String('〇一二三四五六七八九'.indexOf(v === '零' ? '〇' : v)),
    )
  const [t, u] = normalized.split('十')
  return u === undefined ? Number(normalized) : Number(t || 1) * 10 + Number(u || 0)
}

export function wantsScheduleList(input: string) {
  return /^(?:帮我|请|我想)?(?:看看|查看|列出|打开|取消|暂停|恢复|修改|管理|删除|移除)(?:一下)?(?:我|我的|这个|那条|上一个|刚才的|之前的|所有|全部|今天的|明天的)?(?:定时)?(?:提醒|简报|提醒与简报)[。！]?$/.test(
    input.trim(),
  )
}

export function wantsBrief(input: string) {
  const words = input.trim()
  return (
    words.length <= 360 &&
    !/[？?\n]|提醒|不必|不用|不要|别再|不想|如何|怎么|为什么|取消|关闭|停止|暂停|删除/.test(
      words,
    ) &&
    /^(?:请|麻烦你?|帮我)?(?:每(?:天|早|日|晚|周|星期|月|个?工作日)|明早|明晚|今晚|(?:明天|后天|今天)(?=\s*(?:[0-9一二三四五六七八九十两]+[点时:：]|早上|上午|中午|下午|晚上))|\d+(?:小时|分钟)后).{0,22}(?:帮我|给我|为我|自动)?(?:查一下|查查|搜索|查询|搜集|搜一下|检索|跟踪|推送|整理|汇总|发一份|发给我|简报)/.test(
      words,
    )
  )
}
export function wantsReminder(input: string) {
  if (wantsBrief(input)) return true
  const text = input.trim()
  return (
    text.length <= 360 &&
    !/[？?\n]/.test(text) &&
    !/(不必|不想|如何|不用|不要|别再|怎么|不用再|为什么|他说|取消|别|关闭|不再)提醒/.test(text) &&
    (/^(?:(?:麻烦|请)?(?:你|帮我)?)?提醒我/.test(text) ||
      /^(?:请|帮我|麻烦你)?(?:今天|今晚|明天|明早|明晚|后天|早上|上午|下午|晚上|每|周|下周|工作日|半小时|下星期|\d+|[一二三四五六七八九十两]+).{0,30}提醒我/.test(
        text,
      )) &&
    !/(?:说|解释|告诉我)为什么/.test(text)
  )
}

// Suggestions are editable and never schedule anything before confirmation.
export function suggestReminder(raw: string, now = new Date()): Timing {
  const clean = raw.trim().replace(/^(请|麻烦|帮我|麻烦你)?(你)?提醒我[，,：:\s]*/, '')
  const marker = clean.indexOf('提醒我')
  let clock = marker >= 0 ? clean.slice(0, marker) : clean
  clock = clock.replace(/^(请|麻烦你|帮我)/, '')
  const next = new Date(now)
  let bad = false
  let monthlyDay = now.getDate()
  clock = clock.replace(/^半小时(?=后|之后|以后)/, '30分钟')
  next.setSeconds(0, 0)
  const relative = clock.match(/^([\d一二三四五六七八九十两]+)(分钟|小时|天)(?:以后|之后|后)/)
  let repeat: Repeat = 'once'
  if (relative) {
    const n = digits(relative[1])
    if (!Number.isSafeInteger(n) || n < 1 || n > 3650) bad = true
    next.setMinutes(
      next.getMinutes() + (relative[2] === '小时' ? 60 : relative[2] === '天' ? 1440 : 1) * n,
    )
    clock = clock.slice(relative[0].length)
  } else {
    const rhythm = clock.match(
      /^(每个工作日|每工作日|工作日|每天|每日|每晚|每早|每周[一二三四五六日天]?|每星期[一二三四五六日天]?|每月(?:[0-9]{1,2}[日号])?)/,
    )
    if (rhythm) {
      const r = rhythm[0]
      repeat = r.includes('工作日')
        ? 'weekdays'
        : r.startsWith('每月')
          ? 'monthly'
          : /周|星期/.test(r)
            ? 'weekly'
            : 'daily'
      clock = clock.slice(r.length)
      if (r === '每晚') clock = '晚上' + clock
      if (repeat === 'weekly' && /[一二三四五六日天]$/.test(r)) clock = r.slice(1) + clock
      if (repeat === 'monthly' && r.length > 2) clock = r.slice(2) + clock
    }
    const date = clock.match(
      /^(今天|明天|后天|明早|明晚|今晚|(?:下|这)?(?:周|星期)[一二三四五六日天]|(?:\d{1,2}月)?\d{1,2}[号日]|\d{4}-\d\d-\d\d)/,
    )
    let advance = 1
    if (date) {
      const d = date[0]
      clock = clock.slice(d.length)
      if (d.includes('晚')) clock = '晚上' + clock
      if (/^明/.test(d)) next.setDate(next.getDate() + 1)
      else if (d === '后天') next.setDate(next.getDate() + 2)
      else if (/周|星期/.test(d)) {
        const weekday = '日一二三四五六'.indexOf(d.slice(-1).replace('天', '日'))
        let delta = (weekday - next.getDay() + 7) % 7
        if (d.startsWith('下')) delta = ((weekday + 6) % 7) - ((next.getDay() + 6) % 7) + 7
        next.setDate(next.getDate() + delta)
        advance = 7
      } else if (d.includes('-')) {
        const [y, m, n] = d.split('-').map(Number)
        next.setFullYear(y, m - 1, n)
        bad = next.getMonth() !== m - 1 || next.getDate() !== n || y > 9998
      } else if (/[号日]$/.test(d)) {
        const parts = d.slice(0, -1).split('月').map(Number)
        if (parts.length === 2) {
          next.setMonth(parts[0] - 1, parts[1])
          if (next.getMonth() !== parts[0] - 1 || next.getDate() !== parts[1]) bad = true
        } else {
          monthlyDay = parts[0]
          next.setDate(monthlyDay)
          if (monthlyDay < 1 || monthlyDay > 31) bad = true
          if (next.getDate() !== monthlyDay) {
            if (repeat === 'monthly' && !bad) next.setDate(monthlyDay)
            else bad = true
          }
        }
      }
    }
    const hour = clock
      .trimStart()
      .match(
        /^(凌晨|早上|上午|中午|下午|傍晚|晚上|晚间)?\s*([\d一二三四五六七八九十两零〇]{1,3})(?:点|时|:|：)(半|[\d一二三四五六七八九十两零〇]{1,3}分?)?/,
      )
    if (hour) {
      let h = digits(hour[2])
      const min = hour[3] === '半' ? 30 : digits((hour[3] || '0').replace('分', ''))
      if (/晚|下午|傍晚|中午/.test(hour[1] || '') && h < 12) h += 12
      if (/凌晨|上午|早上/.test(hour[1] || '') && h === 12) h = 0
      if (h < 24 && min < 60) {
        next.setHours(h, min, 0, 0)
        clock = clock.trimStart().slice(hour[0].length)
      } else bad = true
    } else next.setHours(/^晚上/.test(clock) ? 20 : 9, 0, 0, 0)
    if (next <= now && repeat === 'monthly' && !bad) {
      do {
        next.setMonth(next.getMonth() + 1, 1)
        next.setDate(monthlyDay)
        if (next.getDate() !== monthlyDay) next.setDate(monthlyDay)
      } while (next <= now)
    } else if (next <= now && (!date || repeat !== 'once' || advance === 7))
      next.setDate(next.getDate() + advance)
    if (repeat === 'weekdays')
      while (next.getDay() === 0 || next.getDay() === 6) next.setDate(next.getDate() + 1)
  }
  const title = (marker >= 0 ? clean.slice(marker + 3) : clock)
    .replace(/^[\s,，：:]/, '')
    .trim()
    .replace(/[。！]$/, '')
  if (bad || !Number.isFinite(next.getTime()))
    return { title, due: 0, offset_minutes: -now.getTimezoneOffset(), repeat }
  return { title, due: next.getTime(), offset_minutes: -next.getTimezoneOffset(), repeat }
}
