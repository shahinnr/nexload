// A made-up program for working on the design in a normal browser: `pnpm dev`, then open
// http://localhost:1420. Add ?fa, ?dark, ?empty, ?many or ?quick. Not part of the build.

import type { Backend } from './api'
import type { Details, Download, Segment, Settings, State, Update } from './types'

const options = new URLSearchParams(location.search)
const MB = 1 << 20
const handlers = new Map<string, ((payload: never) => void)[]>()
const emit = (event: string, payload: unknown) =>
  handlers.get(event)?.forEach((handler) => handler(payload as never))

let settings: Settings = {
  language: options.has('fa') ? 'fa' : 'en',
  theme: options.has('dark') ? 'dark' : 'light',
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
}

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
    createdAt: 1_797_000_000 + id * 900,
    completedAt: state === 'completed' ? 1_797_000_300 + id * 900 : null,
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

function setState(ids: number[], state: State) {
  const changed = downloads.filter((d) => ids.includes(d.id))
  for (const d of changed) Object.assign(d, { state, error: null, activity: null })
  emit('update', { ...empty, changed: changed.map((d) => ({ ...d })) })
}
const empty: Update = {
  reload: false,
  changed: [],
  removed: [],
  progress: [],
  detail: null,
  speeds: null,
}

type Args = { id: number; ids: number[]; url: string; settings: Settings; request: { url: string } }
const commands: Record<string, (args: Args) => unknown> = {
  snapshot: () => ({
    appName: 'Vela',
    version: '0.1.0',
    systemLanguage: 'en',
    mica: false,
    dnsProviders: {
      Cloudflare: 'https://1.1.1.1/dns-query',
      Google: 'https://8.8.8.8/dns-query',
      Quad9: 'https://9.9.9.9/dns-query',
    },
    settings,
    downloads: downloads.map((d) => ({ ...d })),
  }),
  probe: async ({ url }) => {
    await new Promise((done) => setTimeout(done, 600))
    if (url.includes('bad')) throw { kind: 'network', message: 'connection refused' }
    const name = decodeURIComponent(url.split('/').pop() || 'file.bin')
    const archive = name.endsWith('.zip')
    return { name, total: 734 * MB, resumable: !url.includes('once'), contentType: null, archive }
  },
  zip_entries: () =>
    Array.from({ length: 300 }, (_, i) => ({
      name: `photos/2026/IMG_${1000 + i}.jpg`,
      size: (2 + (i % 5)) * MB,
      compressedSize: (2 + (i % 5)) * MB * 0.98,
      folder: false,
      problem: i === 3 ? 'encrypted' : null,
    })),
  add_download: ({ request }) => {
    const d = download(request.url.split('/').pop() || 'file.bin', 'active', 734, 0)
    downloads.push(d)
    emit('update', { ...empty, changed: [{ ...d }] })
    return d.id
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
  clipboard_url: () => 'https://files.example.com/photos-2026.zip',
  open_file: () => {
    throw { kind: 'file_missing', message: 'the file was moved or deleted' }
  },
}

export const mock: Backend = {
  label: options.has('quick') ? 'quick' : 'main',
  call: async (command, args) => structuredClone(await commands[command]?.(args as Args)),
  on: async (event, handler) => {
    handlers.set(event, [...(handlers.get(event) ?? []), handler])
    return () => {}
  },
}
