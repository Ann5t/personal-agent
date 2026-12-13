import type { Overview } from './schema'
const release = /^(0|[1-9][0-9]{0,8})[.](0|[1-9][0-9]{0,8})[.](0|[1-9][0-9]{0,8})$/

export function newer(from: string, to: string) {
  if (!release.test(from) || !release.test(to)) return false
  const current = from.split('.').map(Number)
  const next = to.split('.').map(Number)
  for (let i = 0; i < 3; i++) if (next[i] !== current[i]) return next[i] > current[i]
  return false
}

export function androidInstaller(
  info: Pick<Overview, 'platform' | 'version' | 'linked' | 'android_update'>,
) {
  const { linked, android_update: offer } = info
  if (
    info.platform !== 'android' ||
    !linked ||
    !offer ||
    offer.version !== linked.version ||
    !newer(info.version, linked.version) ||
    !/^[a-f0-9]{64}$/.test(offer.digest) ||
    !Number.isInteger(offer.size) ||
    offer.size <= 0 ||
    offer.size > 32 * 1024 * 1024
  )
    return null
  return { ...offer, owner: linked.id }
}

export const installationMessages: Record<string, string> = {
  loading: '正在从电脑获取并核对安装包…',
  busy: '正在处理上一次下载。',
  saved: '已保存。请在系统文件中点开安装包完成更新。',
  cancelled: '已取消保存',
  invalid: '安装包与本机的应用不匹配，未保存。',
  failed: '获取失败，请确认电脑在线并重新打开设置。',
  write_error: '未能保存，请换个位置再试。',
}
