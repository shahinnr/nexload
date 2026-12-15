// The messages between the page and the program. The Rust side is in
// `src-tauri/src/{commands,manage,hub,after,power,settings,error}.rs`.

import type { Lang } from './languages'

export type State = 'queued' | 'waiting' | 'active' | 'paused' | 'completed' | 'failed'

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
  /** A completed download can still be scanned or unpacked. */
  activity: 'offline' | 'retrying' | 'verifying' | 'joining' | 'scanning' | 'extracting' | null
  total: number | null
  downloaded: number
  resumable: boolean | null
  connections: number | null
  speedLimit: number | null
  sequential: boolean
  /** Put together from pieces: it has no link to renew, and its size is an estimate. */
  planned: boolean
  queue: number
  /** Among the downloads of its queue. */
  position: number
  /** Chosen by the user; otherwise the type of the file decides. */
  category: string | null
  outcome: Outcome
  /** Seconds since 1970. */
  createdAt: number
  completedAt: number | null
}

/** What to do with a file once it is complete. */
export interface After {
  scan: boolean
  extract: boolean
  deleteArchive: boolean
  openFile: boolean
  openFolder: boolean
}

export interface Outcome {
  pending: boolean
  scanned: boolean
  /** The folder with the content of an archive. */
  extracted: string | null
  problem: Failure | null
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

/** A kind of file with its own folder. */
export interface Category {
  id: string
  /** `null` for the ones that the program knows itself, which have translated names. */
  name: string | null
  extensions: string[]
  /** Below the download folder, unless it is a full path. */
  folder: string
}

export interface QueueSettings {
  /** Empty for the main queue. */
  name: string
  maxActive: number
  /** Minutes after midnight. */
  start: number | null
  stop: number | null
  /** Bit 0 is Monday. */
  days: number
  whenDone: WhenDone
}

export type WhenDone = 'nothing' | 'close_app' | 'sleep' | 'hibernate' | 'shut_down'

export interface Queue extends QueueSettings {
  id: number
  running: boolean
}

export interface Countdown {
  action: Exclude<WhenDone, 'nothing'>
  /** Milliseconds since 1970. */
  at: number
}

export interface Settings {
  language: 'system' | Lang
  theme: 'system' | 'light' | 'dark'
  /** One of `presets`, or a colour such as "#6750a4". */
  color: string
  /** Give the background some of the colour as well. */
  tint: boolean
  background: 'solid' | 'mica' | 'glass'
  /** How much shines through glass, in percent. */
  transparency: number
  welcomed: boolean
  /** Look for new versions of the program every day. */
  checkUpdates: boolean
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
  /** The last one is "other", for files that fit nowhere else. */
  categories: Category[]
  sortByType: boolean
  after: After
  watchClipboard: boolean
  browser: BrowserSettings
}

/** Which downloads to take over from browsers. */
export interface BrowserSettings {
  capture: boolean
  /** Show the small window first instead of starting at once. */
  ask: boolean
  files: 'categories' | 'all' | 'types'
  types: string[]
  /** Bytes. */
  minSize: number
  excluded: string[]
  bypassKey: 'alt' | 'ctrl' | 'shift' | 'none'
  /** Show a button next to videos. */
  videoButton: boolean
}

export interface Browser {
  id: 'chrome' | 'edge' | 'firefox' | 'brave' | 'opera' | 'vivaldi'
  /** Whether its store has the extension. */
  store: boolean
  /** Version of the extension. Missing if it has never called. */
  extension?: string
  /** Seconds since 1970. */
  at?: number
}

/** A download that a browser has passed on and that waits for the user's decision. */
export interface Handoff {
  id: number
  url: string
  name: string | null
  size: number | null
  /** How many are waiting behind it. */
  more: number
}

/** What the window for videos is about. */
export interface Wish {
  id: number
  title: string | null
  url: string
}

export interface Media {
  title: string
  seconds: number | null
  /** Best first. */
  choices: MediaChoice[]
  subtitles: Subtitle[]
}

export interface MediaChoice {
  kind: 'video' | 'audio'
  /** Lines of the picture. */
  height: number | null
  fps: number | null
  /** Bits per second. */
  bitrate: number | null
  codec: string | null
  extension: string
  size: number | null
  estimated: boolean
  /** Subtitles can be put into the file. */
  subtitles: boolean
  /** Only for ordinary files. */
  name: string | null
}

export interface Subtitle {
  language: string
  name: string | null
  /** Made by speech recognition. */
  automatic: boolean
}

export interface MediaRequest {
  id: number
  /** Positions in the lists of `Media`. */
  choice: number
  subtitles: number[]
  title: string | null
  directory: string | null
  start: boolean
}

/** A program that helps with videos. */
export interface Component {
  id: 'ytdlp' | 'ffmpeg' | 'deno'
  name: string
  /** `null` if it is not installed. */
  version: string | null
  /** A newer version. */
  update: string | null
}

export interface InstallProgress {
  component: Component['id']
  step: number
  steps: number
  downloaded: number
  total: number | null
}

export interface UpdateState {
  /** Whether this copy can update itself. */
  supported: boolean
  /** The newer version, if one was found. */
  version: string | null
}

export interface Snapshot {
  appName: string
  version: string
  systemLanguage: Lang
  /** Windows can have a translucent background. */
  backdrops: boolean
  dnsProviders: Record<string, string>
  settings: Settings
  downloads: Download[]
  queues: Queue[]
  countdown: Countdown | null
  canSleep: boolean
  canHibernate: boolean
}

export interface FileInfo {
  /** Browsers may know several, of which this one works. */
  url: string
  name: string
  total: number | null
  resumable: boolean
  contentType: string | null
  archive: boolean
  /** No file to keep, but there may be videos in it. */
  page: boolean
}

export interface Place {
  /** `null` is the folder of the category. */
  directory: string | null
  /** `null` is the category that fits the file. */
  category: string | null
  fileName: string | null
}

export interface AddRequest extends Place {
  url: string
  /** From a browser, whose address and cookies count instead of `url`. */
  handoff: number | null
  mirrors: string[]
  checksum: string | null
  sequential: boolean
  queue: number | null
  /** Replace what is there already. */
  overwrite: boolean
  /** `null` follows the settings. */
  after: After | null
  start: boolean
}

/** Something that is there already. */
export interface Duplicate {
  /** `null` if the file is not from a download in the list. */
  id: number | null
  state: State | null
  name: string
  directory: string
}

export type Existing = 'skip' | 'rename' | 'overwrite'

export interface Batch extends Place {
  links: string[]
  queue: number | null
  existing: Existing
  start: boolean
}

/** Year, month and day in the Gregorian calendar. */
export type Day = [number, number, number]

export interface DayStatistics {
  date: Day
  bytes: number
  /** In which something was downloaded. */
  seconds: number
  peak: number
  /** Seconds saved compared with a single connection. */
  saved: number
}

export interface Statistics {
  days: DayStatistics[]
  /** Names and bytes, most first. */
  interfaces: [string, number][]
  hosts: [string, number][]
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
