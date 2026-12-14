import { useSession } from './workspace'
import { deviceApi, describe } from './api'
import { Busy } from './primitives'
import type { RunTarget, DeviceTool } from './schema'

export type LabPackage = {
  ready: boolean
  installing: boolean
  bytes: number
  total: number
  issue?: string | null
}

export type ExecutorStatus = {
  enabled: boolean
  auto_checks?: boolean
  packages?: LabPackage & { modules: string[] }
  node?: LabPackage & { version: string }
  tools?: DeviceTool[]
  ready: boolean
  problem?: string
  target?: RunTarget
}
export type Descriptor = Pick<RunTarget, 'id' | 'platform' | 'architecture' | 'name'> & {
  version: string
}
export const localName = (platform: string) =>
  platform === 'android' ? '安卓手机' : platform === 'windows' ? 'Windows 设备' : 'Linux 设备'

export function platformName(device: Pick<Descriptor, 'platform' | 'architecture'>) {
  const names: Record<string, string> = {
    windows: 'Windows',
    linux: 'Linux',
    android: 'Android',
    aarch64: 'ARM64',
    x86_64: 'x86-64',
  }
  return [device.platform, device.architecture].map((v) => names[v] || v).join(' ')
}

export function ExecutionOption({
  checked,
  onChange,
  busy = false,
  configuring = false,
}: {
  checked: boolean
  onChange: (next: boolean) => void
  busy?: boolean
  configuring?: boolean
}) {
  const { info } = useSession()
  const mobile = info.platform === 'android'
  return (
    <div className="device-role">
      <label className="device-custom">
        <input
          type="checkbox"
          checked={checked}
          disabled={busy}
          onChange={(e) => onChange(e.target.checked)}
        />
        作为执行端
        {busy && <Busy />}
      </label>
      {(!configuring || checked) && (
        <p className="hint">
          {mobile
            ? '在手机上运行受限的 Python 计算，支持基础运算和文本处理。'
            : '在本机隔离运行 Python。'}
          运行这些代码时需要逐次确认，最长 20 秒。
          {info.platform === 'windows' && (
            <>
              {' '}
              使用{' '}
              <a
                href="https://github.com/microsoft/mxc/blob/v1.2.0/docs/telemetry.md"
                target="_blank"
                rel="noopener noreferrer"
              >
                微软 MXC
              </a>
              ，会发送必要的诊断信息。
            </>
          )}
          {info.platform === 'linux' && ' 需要 Python 3、bubblewrap 和用户命名空间。'}
        </p>
      )}
    </div>
  )
}

// Pairing and execution are separate grants. A failed sandbox check must never
// roll back a successful connection or silently enable a less isolated runner.
export async function enableAfterSetup(workspace: string) {
  try {
    await deviceApi({ op: 'executor', enabled: true, workspace })
    return ''
  } catch (error) {
    return '执行端未开启。' + describe(error)
  }
}
