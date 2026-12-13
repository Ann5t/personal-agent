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
  loading: '正在从主服务获取并校验安装包…',
  permission: '请在系统中确认安装权限，或选择仅保存安装包。',
  installing: '等待系统确认安装…',
  updated: '已完成更新。',
  opened: '安装程序已打开。请按提示完成更新。',
  saving: '请选择保存位置。',
  busy: '正在处理上一次下载。',
  saved: '已保存。请在系统文件中点开安装包完成更新。',
  cancelled: '已取消，本机版本未改变。',
  invalid: '安装包与本机的应用不匹配，未保存或安装。',
  failed: '获取失败，请确认主服务在线后重试。',
  write_error: '未能保存，请换个位置再试。',
}
