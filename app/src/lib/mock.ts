// A made-up program for working on the design in a normal browser: `pnpm dev`, then open
// http://localhost:1420. Add ?fa, ?lang=de, ?dark, ?color=teal, ?tint, ?glass, ?welcome, ?update, ?empty, ?many, ?quick, ?handoff (with ?quick),
// ?media (also =missing or =failed) or ?countdown. Not part of the build.

import type { Backend } from './api'
import type { Lang } from './languages'
import type {
  Batch,
  Category,
  Component,
  Day,
  Details,
  Download,
  Handoff,
  MediaChoice,
  Outcome,
  Queue,
  QueueSettings,
  Segment,
  Settings,
  State,
  Update,
} from './types'

const options = new URLSearchParams(location.search)
const MB = 1 << 20
const handlers = new Map<string, ((payload: never) => void)[]>()
const emit = (event: string, payload: unknown) =>
  handlers.get(event)?.forEach((handler) => handler(payload as never))

const category = (id: string, extensions: string): Category => ({
  id,
  name: null,
  extensions: extensions.split(' ').filter(Boolean),
  folder: id === 'other' ? '' : id[0]!.toUpperCase() + id.slice(1),
})

let settings: Settings = {
  language: options.has('fa') ? 'fa' : ((options.get('lang') ?? 'en') as Lang),
  theme: options.has('dark') ? 'dark' : 'light',
  color: options.get('color') ?? 'indigo',
  tint: options.has('tint'),
  background: options.has('glass') ? 'glass' : 'solid',
  transparency: Number(options.get('glass') || 80),
  welcomed: !options.has('welcome'),
  checkUpdates: true,
  downloadFolder: 'C:\\Users\\Sara\\Downloads',
  closeToTray: true,
  resumeOnStart: true,
  notifyCompleted: true,
  notifyFailed: true,
  quickAddHotkey: 'Ctrl+Shift+D',
  connections: null,
  maxPerHost: 16,
  maxTotal: 64,
  proxyMode: 'system',
  proxyUrl: '',
  dns: 'system',
  bonding: true,
  mixVpn: false,
  metered: 'normal',
  meteredLimit: MB,
  caps: { phone: { session: null, day: 2 * 1024 * MB, month: null } },
  limitSpeed: false,
  speedLimit: 5 * MB,
  smartMode: false,
  categories: [
    category('compressed', 'zip rar 7z gz'),
    category('documents', 'pdf docx txt'),
    category('music', 'mp3 flac'),
    category('video', 'mp4 mkv webm'),
    category('programs', 'exe msi iso'),
    category('other', ''),
  ],
  sortByType: true,
  after: { scan: false, extract: false, deleteArchive: false, openFile: false, openFolder: false },
  watchClipboard: false,
  browser: {
    capture: true,
    ask: true,
    files: 'categories',
    types: [],
    minSize: 0,
    excluded: ['drive.example.com'],
    bypassKey: 'alt',
    videoButton: true,
  },
}
let handoffs: Handoff[] = options.has('handoff')
  ? ['holiday.zip', 'tutorial.mkv', 'bad.iso'].map((name, i) => ({
      id: i + 1,
      url: `https://files.example.com/${name}`,
      name,
      size: 734 * MB,
      more: 2 - i,
    }))
  : []

const kind = options.get('media')
let components: Component[] = [
  { id: 'ytdlp', name: 'yt-dlp', version: '2026.11.02', update: '2026.12.12' },
  { id: 'ffmpeg', name: 'ffmpeg', version: '9.1', update: null },
  { id: 'deno', name: 'deno', version: 'v2.9.9', update: null },
]
if (kind === 'missing') components = components.map((c) => ({ ...c, version: null, update: null }))
const video = (height: number, fps: number, size: number): MediaChoice => ({
  kind: 'video',
  height,
  fps,
  bitrate: null,
  codec: height > 1080 ? 'AV1' : 'H.264',
  extension: 'mp4',
  size: size * MB,
  estimated: height < 360,
  subtitles: true,
  name: null,
})
const sound = (extension: string, codec: string | null): MediaChoice => ({
  ...video(0, 0, 9.8),
  kind: 'audio',
  height: null,
  fps: null,
  bitrate: 129_500,
  codec,
  extension,
  subtitles: false,
  estimated: extension === 'mp3',
})

const everyDay = { start: null, stop: null, days: 127 }
let queues: Queue[] = [
  { id: 1, name: '', running: true, maxActive: 4, whenDone: 'nothing', ...everyDay },
  {
    id: 2,
    name: options.has('fa') ? 'شبانه' : 'At night',
    running: false,
    maxActive: 2,
    whenDone: 'shut_down',
    start: 120,
    stop: 480,
    days: 0b0011111,
  },
]
const changeQueues = (next: Queue[]) => emit('queues', (queues = next))

const nothing: Outcome = { pending: false, scanned: false, extracted: null, problem: null }
const now = Math.floor(Date.now() / 1000)
let lastId = 0
function download(name: string, state: State, total: number | null, done: number): Download {
  const id = ++lastId
  return {
    id,
    name,
    state,
    total: total && total * MB,
    url: `https://files.example.com/pub/${encodeURIComponent(name)}?token=0123456789abcdef`,
    directory: 'C:\\Users\\Sara\\Downloads',
    error: null,
    activity: null,
    downloaded: Math.round((total ?? 100) * MB * done),
    resumable: total !== null,
    connections: null,
    speedLimit: null,
    sequential: false,
    planned: false,
    queue: 1,
    position: id,
    category: null,
    outcome: nothing,
    createdAt: now - 900_000 + id * 900,
    completedAt: state === 'completed' ? now - id * 40_000 : null,
  }
}

const failed = (d: Download, kind: string): Download => ({
  ...d,
  error: { kind, message: 'server replied with status 403' },
})

const downloads: Download[] = options.has('empty')
  ? []
  : [
      download('annual-report-2026.pdf', 'completed', 8.4, 1),
      download('گزارش سالانه ۱۴۰۵.docx', 'completed', 2.1, 1),
      download('Persian Lofi Mix.flac', 'completed', 412, 1),
      {
        ...download('holiday-photos.zip', 'completed', 840, 1),
        outcome: { ...nothing, extracted: 'C:\\Users\\Sara\\Downloads\\Compressed\\holiday-photos' },
      },
      {
        ...download('old-backup.rar', 'completed', 120, 1),
        outcome: { ...nothing, problem: { kind: 'archive_password', message: 'Passphrase required' } },
      },
      { ...download('game-demo.zip', 'completed', 2300, 1), activity: 'extracting' },
      { ...download('course-part-2.mp4', 'waiting', 650, 0), queue: 2 },
      { ...download('course-part-1.mp4', 'waiting', 620, 0), queue: 2 },
      download('podcast-episode-12.mp3', 'waiting', 48, 0),
      failed(download('dataset-images-part3.tar.gz', 'failed', 5230, 0.62), 'link_expired'),
      failed(download('backup.7z', 'paused', 900, 0.3), 'data_cap_reached'),
      download('node-v24.11.0-x64.msi', 'paused', 31, 0.45),
      download('live-stream-recording', 'active', null, 0.4),
      { ...download('tutorial.mkv', 'active', 700, 0.1), activity: 'offline' },
      download('design-conference-keynote-2026.mp4', 'active', 1840, 0.36),
      download('ubuntu-26.04-desktop-amd64.iso', 'active', 5900, 0.12),
    ]
if (options.has('many')) {
  for (let i = 0; i < 5000; i++) downloads.push(download(`archive-${i}.zip`, 'completed', 20 + i, 1))
}

/** Sixteen parts, each partly done. */
function parts(d: Download): Segment[] {
  const total = d.total ?? 0
  const done = total ? d.downloaded / total : 0
  return Array.from({ length: 16 }, (_, i) => {
    const start = Math.round((total / 16) * i)
    const end = Math.round((total / 16) * (i + 1))
    const share = Math.min(1, done * (0.5 + ((i * 7) % 11) / 10))
    return [start, Math.round(start + (end - start) * share), end, d.state === 'active' && share < 1]
  })
}

const speeds = new Map<number, number[]>()
const speedOf = (d: Download, i: number) =>
  d.activity ? 0 : Math.round((6 + (d.id % 5) * 4 + Math.sin(i / 9 + d.id) * 2) * MB)

function details(id: number): Details {
  const d = downloads.find((x) => x.id === id)!
  const now = Date.now()
  const gone = { kind: 'network', message: 'connection reset' }
  return {
    id,
    mirrors: d.id % 2 ? [] : ['https://mirror.example.org/file'],
    checksum: d.id % 3 ? null : `sha256:${'9f'.repeat(32)}`,
    segments: parts(d),
    interfaces: [
      { name: 'Ethernet', connections: 9, received: d.downloaded * 0.7 },
      { name: 'گوشی سارا', connections: 4, received: d.downloaded * 0.3 },
    ],
    playable: d.name.endsWith('.mp4'),
    speeds: speeds.get(id) ?? [],
    log: [
      { time: now - 95000, what: 'started', subject: null, error: null },
      { time: now - 61000, what: 'retrying', subject: null, error: gone },
      { time: now - 20000, what: 'source_dropped', subject: 'https://old.example/f', error: gone },
    ],
  }
}

let tick = 0
let watched: number | null = null
setInterval(() => {
  tick++
  const active = downloads.filter((d) => d.state === 'active')
  const update: Update = {
    reload: false,
    changed: [],
    removed: [],
    progress: active.map((d) => {
      const speed = speedOf(d, tick / 10)
      d.downloaded = Math.min(d.total ?? Infinity, d.downloaded + speed / 10)
      const remaining = d.total && speed ? (d.total - d.downloaded) / speed : null
      const { id, downloaded, total } = d
      return { id, downloaded, total, speed, connections: speed ? 13 : 0, remaining }
    }),
    detail: null,
    speeds: null,
  }
  const d = active.find((x) => x.id === watched)
  if (d) {
    const { segments, interfaces, playable, id } = details(d.id)
    update.detail = { id, segments, interfaces, playable, log: [] }
  }
  if (tick % 10 === 0) {
    update.speeds = {}
    for (const { id, speed } of update.progress) {
      speeds.set(id, [...(speeds.get(id) ?? []), speed])
      update.speeds[id] = speed
    }
  }
  emit('update', update)
}, 100)
for (const d of downloads.filter((x) => x.state === 'active')) {
  speeds.set(d.id, Array.from({ length: 90 }, (_, i) => Math.round(speedOf(d, i - 90) * Math.min(1, i / 8))))
}

const setState = (ids: number[], state: State) =>
  change(ids, () => ({ state, error: null, activity: null }))
const empty: Update = {
  reload: false,
  changed: [],
  removed: [],
  progress: [],
  detail: null,
  speeds: null,
}

type Args = {
  id: number
  ids: number[]
  url: string
  settings: Settings
  request: { url: string; overwrite: boolean }
  queue: unknown
  run: boolean
  first: boolean
  text: string
  batch: Batch
  since: Day
  handoff: number | null
  update: Component['id'] | null
  on: boolean
}

function change(ids: number[], values: (d: Download) => Partial<Download>) {
  const changed = downloads.filter((d) => ids.includes(d.id))
  for (const d of changed) Object.assign(d, values(d))
  emit('update', { ...empty, changed: changed.map((d) => ({ ...d })) })
}

const add = (url: string, state: State) => {
  const d = download(url.split('/').pop() || 'file.bin', state, 734, 0)
  downloads.push(d)
  emit('update', { ...empty, changed: [{ ...d }] })
  return d.id
}

async function install(update: Component['id'] | null) {
  const wanted = components.filter((c) => (update ? c.id === update : !c.version))
  for (const [step, { id }] of wanted.entries()) {
    for (let i = 0; i <= 10; i++) {
      const [downloaded, total] = [i * 3 * MB, 30 * MB]
      emit('installing', { component: id, step, steps: wanted.length, downloaded, total })
      await new Promise((done) => setTimeout(done, 80))
    }
    const version = '2026.12.12'
    components = components.map((c) => (c.id === id ? { ...c, version, update: null } : c))
  }
  emit('components', components)
}

let autostart = false

const commands: Record<string, (args: Args) => unknown> = {
  autostart: () => autostart,
  set_autostart: ({ on }) => void (autostart = on),
  update_state: () => ({ supported: true, version: options.has('update') ? '0.2.0' : null }),
  check_update: () => ({ supported: true, version: options.has('update') ? '0.2.0' : null }),
  install_update: () => new Promise((done) => setTimeout(done, 3000)),
  snapshot: () => ({
    appName: 'Nexload',
    version: '0.1.0',
    systemLanguage: 'en',
    backdrops: true,
    dnsProviders: {
      Cloudflare: 'https://1.1.1.1/dns-query',
      Google: 'https://8.8.8.8/dns-query',
      Quad9: 'https://9.9.9.9/dns-query',
    },
    settings,
    downloads: downloads.map((d) => ({ ...d })),
    queues,
    countdown: options.has('countdown') ? { action: 'shut_down', at: Date.now() + 60_000 } : null,
    canSleep: true,
    canHibernate: true,
  }),
  probe: async ({ url }) => {
    await new Promise((done) => setTimeout(done, 600))
    if (url.includes('bad')) throw { kind: 'browser_only', message: 'connection refused' }
    const name = decodeURIComponent(url.split('/').pop() || 'file.bin')
    const archive = name.endsWith('.zip')
    return { url, name, total: 734 * MB, resumable: !url.includes('once'), contentType: null, archive, page: name.startsWith('watch') }
  },
  zip_entries: () =>
    Array.from({ length: 300 }, (_, i) => ({
      name: `photos/2026/IMG_${1000 + i}.jpg`,
      size: (2 + (i % 5)) * MB,
      compressedSize: (2 + (i % 5)) * MB * 0.98,
      folder: false,
      problem: i === 3 ? 'encrypted' : null,
    })),
  add_download: ({ request }) => add(request.url, 'active'),
  find_duplicate: ({ url }) => {
    const name = url.split('/').pop()
    const same = downloads.find((d) => d.name === name)
    return same ? { id: same.id, state: same.state, name, directory: same.directory } : null
  },
  parse_links: ({ text }) => text.match(/https?:\/\/\S+/g) ?? [],
  pick_link_file: () => 'https://files.example.com/a.zip\nhttps://files.example.com/b.zip',
  add_batch: ({ batch }) => {
    batch.links.forEach((link) => add(link, 'waiting'))
    return { added: batch.links.length, skipped: 0 }
  },
  add_queue: ({ queue }) => changeQueues([...queues, { ...(queue as QueueSettings), id: Date.now(), running: true }]),
  change_queue: ({ id, queue }) =>
    changeQueues(queues.map((q) => (q.id === id ? { ...q, ...(queue as QueueSettings) } : q))),
  remove_queue: ({ id }) => {
    change(
      downloads.filter((d) => d.queue === id).map((d) => d.id),
      () => ({ queue: 1 }),
    )
    changeQueues(queues.filter((q) => q.id !== id))
  },
  run_queue: ({ id, run }) =>
    changeQueues(queues.map((q) => (q.id === id ? { ...q, running: run } : q))),
  set_queue: ({ ids, queue }) => change(ids, () => ({ queue: queue as number })),
  set_place: ({ ids, first }) => {
    const places = downloads.map((d) => d.position)
    const edge = first ? Math.min(...places) - 1 : Math.max(...places) + 1
    change(ids, () => ({ position: edge }))
  },
  start_now: ({ ids }) => setState(ids, 'active'),
  cancel_countdown: () => emit('countdown', null),
  statistics: ({ since: [year, month, day] }) => {
    if (options.has('empty')) return { days: [], interfaces: [], hosts: [] }
    const days = []
    const end = Date.now()
    for (let at = Date.UTC(year, month - 1, day), i = 0; at <= end; at += 86_400_000, i++) {
      const date = new Date(at)
      const bytes = i % 6 === 4 ? 0 : Math.round((1 + Math.abs(Math.sin(i * 1.7)) * 9) * 1024 * MB)
      const seconds = Math.round(bytes / (14 * MB))
      days.push({
        date: [date.getUTCFullYear(), date.getUTCMonth() + 1, date.getUTCDate()],
        bytes,
        seconds,
        peak: bytes ? (20 + (i % 7)) * MB : 0,
        saved: seconds * 2,
      })
    }
    const sum = days.reduce((all, d) => all + d.bytes, 0)
    return {
      days,
      interfaces: [
        ['Ethernet', sum * 0.71],
        ['گوشی سارا', sum * 0.29],
      ],
      hosts: [
        ['releases.ubuntu.com', sum * 0.41],
        ['files.example.com', sum * 0.22],
        ['cdn.kernel.org', sum * 0.13],
        ['very-long-name-of-a-server.download.example.co.uk', sum * 0.004],
      ],
    }
  },
  start: ({ ids }) => setState(ids, 'active'),
  pause: ({ ids }) => setState(ids, 'paused'),
  start_all: () => setState(downloads.filter((d) => d.state === 'paused').map((d) => d.id), 'active'),
  pause_all: () => setState(downloads.filter((d) => d.state === 'active').map((d) => d.id), 'paused'),
  remove: ({ ids }) => {
    downloads.splice(0, downloads.length, ...downloads.filter((d) => !ids.includes(d.id)))
    emit('update', { ...empty, removed: ids })
  },
  details: ({ id }) => details((watched = id)),
  watch: ({ id }) => void (watched = id),
  interfaces: () => [
    {
      id: 'lan',
      name: 'Ethernet',
      kind: 'ethernet',
      metered: false,
      used: { session: 9000 * MB, day: 9000 * MB, month: 91000 * MB },
      remaining: null,
    },
    {
      id: 'phone',
      name: 'گوشی سارا',
      kind: 'mobile',
      metered: true,
      used: { session: 700 * MB, day: 700 * MB, month: 5100 * MB },
      remaining: 1348 * MB,
    },
  ],
  save_settings: ({ settings: next }) => {
    if (next.proxyMode === 'manual' && !next.proxyUrl.includes('://')) {
      throw { kind: 'proxy', message: 'invalid proxy: relative URL without a base' }
    }
    settings = next
    emit('settings', settings)
  },
  next_handoff: () => handoffs[0] ?? null,
  close_quick_add: ({ handoff }) => {
    handoffs = handoffs.filter(({ id }) => id !== handoff)
    emit('reopened', null)
  },
  next_media: () => ({
    id: 1,
    title: 'Big Buck Bunny',
    url: 'https://www.video.example/watch?v=1',
  }),
  inspect_media: async () => {
    await new Promise((done) => setTimeout(done, 700))
    if (components.some((c) => !c.version)) throw { kind: 'component_missing', message: 'missing' }
    if (kind === 'failed' && components[0]!.update) {
      throw { kind: 'component_failed', message: 'yt-dlp: ERROR: Unable to extract data' }
    }
    return {
      title: options.has('fa') ? 'خرگوش بزرگ، فیلم کوتاه' : 'Big Buck Bunny – Short Film',
      seconds: 635,
      choices: [
        video(2160, 60, 1240),
        video(1440, 60, 610),
        video(1080, 60, 214),
        video(720, 60, 118),
        video(480, 30, 54),
        video(240, 30, 14),
        sound('m4a', 'AAC'),
        sound('mp3', null),
      ],
      subtitles: [
        { language: 'en', name: 'English', automatic: false },
        { language: 'fa', name: 'Persian', automatic: false },
        { language: 'de-orig', name: null, automatic: true },
      ],
    }
  },
  download_media: () => 1,
  components_state: () => components,
  install_components: ({ update }) => install(update),
  browsers: () => [
    { id: 'chrome', store: true, extension: '0.1.0', at: now - 60 },
    { id: 'edge', store: true },
    { id: 'brave', store: false },
    { id: 'firefox' },
  ],
  await_link: ({ id }) =>
    void setTimeout(
      () =>
        change([id], (d) => ({ state: 'active', error: null, url: `${d.url}&renewed` })),
      1500,
    ),
  clipboard_url: () => 'https://files.example.com/photos-2026.zip',
  open_file: () => {
    throw { kind: 'file_missing', message: 'the file was moved or deleted' }
  },
}

export const mock: Backend = {
  label: options.has('quick') ? 'quick' : options.has('media') ? 'media' : 'main',
  call: async (command, args) => structuredClone(await commands[command]?.(args as Args)),
  on: async (event, handler) => {
    handlers.set(event, [...(handlers.get(event) ?? []), handler])
    return () => {}
  },
}
