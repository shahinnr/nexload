// The messages between the page and the program. The Rust side is in
// `src-tauri/src/{commands,hub,settings,error}.rs`.

export type State = 'queued' | 'active' | 'paused' | 'completed' | 'failed'

export interface Failure {
  kind: string
  message: string
}

export interface Download {
  id: number
  url: string
  name: string
  directory: string
  state: State
  error: Failure | null
  activity: 'offline' | 'retrying' | 'verifying' | null
  total: number | null
  downloaded: number
  resumable: boolean | null
  connections: number | null
  speedLimit: number | null
  sequential: boolean
  /** Seconds since 1970. */
  createdAt: number
  completedAt: number | null
}

export interface Progress {
  id: number
  downloaded: number
  total: number | null
  speed: number
  connections: number
  remaining: number | null
}

/** Start, written, end, and whether a connection works on it. */
export type Segment = [number, number, number, boolean]

export interface Share {
  name: string
  connections: number
  received: number
}

export interface LogEntry {
  /** Milliseconds since 1970. */
  time: number
  what: string
  subject: string | null
  error: Failure | null
}

export interface Details {
  id: number
  mirrors: string[]
  checksum: string | null
  segments: Segment[]
  interfaces: Share[]
  playable: boolean
  speeds: number[]
  log: LogEntry[]
}

export interface Update {
  reload: boolean
  changed: Download[]
  removed: number[]
  progress: Progress[]
  detail: {
    id: number
    segments: Segment[]
    interfaces: Share[]
    playable: boolean
    log: LogEntry[]
  } | null
  speeds: Record<string, number> | null
}

export interface Cap {
  session: number | null
  day: number | null
  month: number | null
}

export interface Settings {
  language: 'system' | 'en' | 'fa'
  theme: 'system' | 'light' | 'dark'
  downloadFolder: string
  closeToTray: boolean
  resumeOnStart: boolean
  notifyCompleted: boolean
  notifyFailed: boolean
  quickAddHotkey: string | null
  connections: number | null
  maxPerHost: number
  maxTotal: number
  proxyMode: 'system' | 'direct' | 'manual'
  proxyUrl: string
  dns: string
  bonding: boolean
  mixVpn: boolean
  metered: 'normal' | 'avoid' | 'limit'
  meteredLimit: number
  caps: Record<string, Cap>
  limitSpeed: boolean
  speedLimit: number
  smartMode: boolean
}

export interface Snapshot {
  appName: string
  version: string
  systemLanguage: 'en' | 'fa'
  mica: boolean
  dnsProviders: Record<string, string>
  settings: Settings
  downloads: Download[]
}

export interface FileInfo {
  name: string
  total: number | null
  resumable: boolean
  contentType: string | null
  archive: boolean
}

export interface AddRequest {
  url: string
  directory: string
  fileName: string | null
  mirrors: string[]
  checksum: string | null
  sequential: boolean
  start: boolean
}

export interface ZipEntry {
  name: string
  size: number
  compressedSize: number
  folder: boolean
  problem: 'encrypted' | 'method' | null
}

export interface Interface {
  id: string
  name: string
  kind: 'ethernet' | 'wifi' | 'mobile' | 'vpn' | 'other'
  metered: boolean
  used: { session: number; day: number; month: number }
  remaining: number | null
}
