import type { Reminder } from './reminder-time'
import type { Control, Limits, Progress, WorkerModel } from './goal-state'
export type Mode = 'off' | 'model' | 'multiple'
export type Api =
  | 'chat'
  | 'chatgpt'
  | 'responses'
  | 'deepseek'
  | 'brave'
  | 'searxng'
  | 'duckduckgo'
  | 'tavily'
  | 'deepseek_search'
  | 'perplexity'
  | 'exa'
  | 'bocha'
  | 'you_com'
  | 'firecrawl'
  | 'custom_search'
export type Model = {
  id: string
  name: string
  effort: string[]
  persistent?: boolean
  native_search: boolean
  images: boolean
  no_functions?: boolean
}
export type Service = {
  id: string
  name: string
  endpoint: string
  api: Api
  models: Model[]
  has_key: boolean
}
export type Choice = {
  team?: Partial<Record<'code' | 'research' | 'check', string>>
  service: string
  model: string
  effort: string
  web: Mode
  sources: string[]
}
export type Sharing = 'once' | 'single' | 'remember'
export type Space = {
  access?: string[]
  instructions: string
  pinned: boolean
  removed?: number
  id: string
  kind: 'chat' | 'project'
  title: string
  archived: boolean
  parent: string | null
  defaults: Choice
  revision: number
  updated: number
}
export type Citation = {
  id: string
  title: string
  version: number
  url: string
  page_images?: number[]
  second?: number
  page_date?: string
  opened_at?: number
  via: string[]
  excerpt?: string
  show_passage?: boolean
  anchors?: number[]
  page?: number | null
}
export type SearchCheck = {
  source: string
  name: string
  native: boolean
  count: number
  checked: number
  error: string
  attempt: number
  retry_until: number
}
export type QuoteOrigin = { space: string; message: string }
export type Change = {
  original: Citation
  candidate: Citation
  reason: string
  accepted: number | null
}
export type CheckRecord = {
  runtime: string
  code: string
  inputs: string[]
  output: string
  status: string
  accepted: boolean
  duration_ms: number
  created: string[]
}
export type Details = {
  reviews?: {
    title: string
    service: string
    model: string
    calls: number
    result?: string | null
    failed: boolean
  }[]
  local_note?: boolean
  revises?: string
  changes?: Change[]
  skill?: { name: string; id: string; revision: number }
  memories?: { message: string; revision: number }[]
  recalled?: { message: string; role: 'user' | 'assistant'; created: number; excerpt: string }[]
  activity?: { check?: CheckRecord; action: string; label: string; at: number; success: boolean }[]
  model_calls?: number
  usage?: { input: number; output: number; cached: number; reasoning: number; reports: number }
  progress?: Progress
  public_query?: string
  native_search?: boolean
  search_day?: { date: string; offset_minutes: number }
  checks?: SearchCheck[]
  choice: Choice
  service_name: string
  files: Citation[]
  citations: Citation[]
  quote: string
  quote_from?: QuoteOrigin
  reply_to: string | null
  error: string
  known: boolean
  note: string
}
export type Message = {
  id: string
  space: string
  role: 'user' | 'assistant'
  body: string
  phase: 'pending' | 'running' | 'complete' | 'stopped' | 'failed' | 'interrupted'
  created: number
  details: Details
}
export type Doc = {
  origin: 'upload' | 'attachment' | 'note' | 'answer' | 'device' | 'notice' | 'saved'
  note_from?: string
  id: string
  space: string
  name: string
  mime: string
  size: number
  shared: boolean
  version: number
  updated: number
  summary: string
  digest: string
  source: string
}
export type Revision = {
  version: number
  created: number
  source: string
  size: number
  digest: string
}
export type NumericTable = { headers: string[]; rows: string[][] }
export type Content = {
  chunked?: boolean
  readable?: [string, string] | null
  document: Doc
  text: string
  data: string | null
  table?: NumericTable | null
  origin?: [string, string] | null
}
// Must match crates/protocol/src/lib.rs PROTOCOL. The server reports it in overview.
export const PROTOCOL = 1
export type ClientAccess = { devices: boolean; backup: boolean }
export type PublicDns = 'system' | 'cloudflare' | 'google'
export type Overview = {
  public_dns: PublicDns
  client_access?: ClientAccess
  android_update?: { version: string; digest: string; size: number }
  skills?: number
  has_local_data?: boolean
  trash: Record<string, number>
  inbox?: {
    enabled: boolean
    unread: number
    latest: string | null
    quiet: boolean
    excluded: string[]
  }
  attention?: string[]
  linked?: {
    id: string
    name: string
    platform: string
    architecture: string
    version: string
  }
  version: string
  protocol: number
  platform: string
  architecture: string
  revision: number
  spaces: Space[]
  removed_spaces: Space[]
  defaults: Choice
  services: Service[]
  busy: string[]
}
export type Thread = {
  background?: Message[]
  runs?: DeviceRun[]
  space: Space
  messages: Message[]
  files: Doc[]
  revision: number
  has_earlier: boolean
}
export type Hit = {
  target: string
  page?: number | null
  version?: number | null
  space: string
  title: string
  excerpt: string
  kind: 'file' | 'chat' | 'project' | 'notice' | 'memory'
}
export type Upload = {
  name: string
  mime: string
  data: string
  staged?: { id: string; size: number }
  shared: boolean
  pages?: string[]
}
export type Reading = {
  page: number
  anchor: string
  offset: number
  bottom: boolean
  paragraph?: { index: number; height: number; offset: number }
}
export type Draft = {
  skill_ref?: { id: string; revision: number }
  worker?: WorkerModel
  solo?: boolean
  quote_from?: QuoteOrigin
  goal?: Limits | null
  request: string
  text: string
  quote: string
  references: Citation[]
  revises?: string
  choice: Choice | null
}
export type Compose = Draft & {
  attachments: Attachment[]
  originals?: { service: string; model: string; endpoint: string; items: (File | Citation)[] }
}
export type Attachment = { file: File; shared: boolean }
export type Sent = { space: string; user: string; answer: string }
export type DeviceTool = {
  mcp?: { name: string; origin: string; fingerprint: string; schema: Record<string, unknown> }
  key: string
  title: string
  impact: string
  seconds: number
  input: boolean
}
export type RunTarget = {
  tools?: DeviceTool[]
  id: string
  name: string
  platform: string
  architecture: string
  runtime: string
}
export type RunStage =
  | 'waiting'
  | 'approved'
  | 'received'
  | 'granted'
  | 'running'
  | 'stopping'
  | 'stopped'
  | 'completed'
  | 'rejected'
  | 'expired'
  | 'failed'
  | 'uncertain'
export type InputFile = Pick<Doc, 'id' | 'name' | 'version' | 'digest' | 'size'> & {
  window?: { offset: number; length: number; digest?: string }
}
export type DeviceRun = {
  access?: 'read_files' | 'explain'
  input_removed?: boolean
  readout?: { phase: Message['phase']; body: string; usage?: Details['usage'] }
  files?: Citation[]
  ticket: {
    input?: InputFile
    id: string
    message: string
    expires: number
    proposal: { target: RunTarget; title: string; code: string; tool?: string }
  }
  fingerprint: string
  stage: RunStage
  created: number
  updated: number
  output: string
  note: string
  approved: number | null
  received: number | null
  granted: number | null
  started: number | null
  stop_requested: number | null
}
export type PageSource =
  | { type: 'bundle'; id: string; version: number; entry: string }
  | { type: 'answer'; message: string; html: string }
  | { type: 'document'; id: string; version: number }

export type Panel =
  | { view: 'copyFile'; file: Doc }
  | { view: 'formula'; value: string }
  | { view: 'live'; device?: string }
  | { view: 'screen'; env: 'browser' | 'desktop'; name: string; viewer: string; session: string }
  | { view: 'windowsSetup' }
  | { view: 'reminders' }
  | {
      view: 'reminder'
      message?: Message
      control?: Control
      item?: Reminder
      instead?: () => void
    }
  | { view: 'allowPreview' }
  | { view: 'preview'; source: PageSource }
  | { view: 'quote'; text: string; from?: QuoteOrigin; draft: boolean }
  | { view: 'review'; message: string; change: Change; basedOn?: number }
  | { view: 'reviewResult'; id: string; base: number }
  | { view: 'note'; message: string; space: string; text: string; original?: Doc }
  | {
      view: 'goal'
      id: string
      pause?: Control
      guide?: Control
      revision?: number
      resume?: boolean
    }
  | {
      view: 'ongoing'
      purpose?: 'status' | 'pause' | 'resume' | 'guide'
      control?: Control
      instead?: () => void
    }
  | { view: 'inbox'; focus?: string; archived?: boolean; before?: [number, string] }
  | { view: 'inboxSettings' }
  | { view: 'skills'; space?: string; choose?: boolean; from?: string }
  | { view: 'memories'; space?: string }
  | { view: 'remember'; space: string; source: string; seed?: string }
  | {
      view: 'noticeFile'
      notice: string
      file: { mime: string; id: string; name: string; digest: string; url: string; size: number }
    }
  | { view: 'progress'; id?: string }
  | { view: 'runCode'; message: string; code: string }
  | { view: 'spaceSettings'; id: string }
  | { view: 'title' | 'move'; id?: string }
  | { view: 'create' | 'archive' | 'removedSpaces' }
  | { view: 'instructions' | 'removeSpace' | 'exportConversation' | 'serviceAccess'; item: Space }
  | { view: 'backup'; exporting: boolean }
  | { view: 'settings'; tab?: 'models' | 'web' | 'devices' | 'about' }
  | { view: 'createLocal' }
  | { view: 'devices' }
  | { view: 'connect'; service?: Service }
  | { view: 'webSource'; service?: Service }
  | { view: 'importFolder'; space: Space; entries: import('./folder-input').LocalSource[] }
  | { view: 'files'; global: boolean }
  | { view: 'trash'; space?: string }
  | { view: 'search'; global: boolean; query?: string }
  | { view: 'file'; id: string; version?: number; page?: number | null; second?: number }
  | { view: 'history'; doc: Doc }
  | { view: 'message'; message: Message }
  | { view: 'evidence'; message: Message }
  | { view: 'revise'; source: Message; answer?: Message; redirect?: Control }
  | { view: 'permission'; worker?: WorkerModel; choice: Choice; proceed: (scope: Sharing) => void }

export const emptyChoice: Choice = { service: '', model: '', effort: '', web: 'off', sources: [] }
export const preset = (s: Service, m: Model): Choice => ({
  ...emptyChoice,
  service: s.id,
  model: m.id,
})

export function lookup(info: Overview, choice: Choice) {
  const service = info.services.find((s) => s.id === choice.service)
  const model = service?.models.find((m) => m.id === choice.model)
  return { service, model }
}
export const intensity: Record<string, string> = {
  off: '关闭',
  none: '关闭',
  minimal: '极低',
  low: '低',
  medium: '中',
  high: '高',
  xhigh: '超高',
  max: '最高',
}
export const modeLabels: Record<Mode, string> = {
  off: '不联网',
  model: '模型联网',
  multiple: '多源搜索',
}
export const active = (m: Message) => m.phase === 'pending' || m.phase === 'running'
export const bytes = (n: number) =>
  n < 1024
    ? n + ' B'
    : n < 1048576
      ? Math.ceil(n / 1024) + ' KB'
      : n < 1073741824
        ? (n / 1048576).toFixed(1) + ' MB'
        : (n / 1073741824).toFixed(2) + ' GB'
export const date = (t: number) =>
  new Date(t).toLocaleString('zh-CN', {
    month: 'short',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  })
export const newRequest = () =>
  Array.from(crypto.getRandomValues(new Uint8Array(16)), (n) =>
    n.toString(16).padStart(2, '0'),
  ).join('')
