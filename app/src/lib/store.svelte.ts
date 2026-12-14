// Everything the main window shows. Views read from here and call the methods.

import { SvelteSet } from 'svelte/reactivity'
import { api, asFailure, events } from './api'
import { fileType, type FileType, host } from './files'
import { has, setLanguage, t } from './i18n.svelte'
import type { Details, Download, Failure, Settings, Snapshot, Update } from './types'

/** Seconds of speed history in the detail panel. */
const HISTORY = 600

export type Filter = 'all' | 'active' | 'paused' | 'completed' | 'failed' | FileType

/**
 * One row. The numbers that change ten times per second are separate from the rest, so
 * that progress redraws one row and not the whole list.
 */
export class Item {
  info = $state.raw() as Download
  downloaded = $state(0)
  total = $state<number | null>(null)
  speed = $state(0)
  connections = $state(0)
  remaining = $state<number | null>(null)
  type = $derived(fileType(this.info.name))
  fraction = $derived(this.total ? Math.min(1, this.downloaded / this.total) : null)

  constructor(info: Download) {
    this.update(info)
  }

  update(info: Download) {
    this.info = info
    this.downloaded = info.state === 'completed' ? (info.total ?? info.downloaded) : info.downloaded
    this.total = info.total
    if (info.state !== 'active') {
      this.speed = 0
      this.connections = 0
      this.remaining = null
    }
  }

  get id() {
    return this.info.id
  }

  get active() {
    return this.info.state === 'active'
  }
}

export interface Toast {
  id: number
  kind: 'good' | 'bad' | 'info'
  text: string
  detail?: string
  /** A finished download that can be opened from here. */
  open?: number
}

export type Panel =
  | { name: 'add'; url: string }
  | { name: 'settings'; page: string }
  | { name: 'palette' }
  | { name: 'remove'; ids: number[] }
  | { name: 'refresh'; id: number }
  | { name: 'restart'; id: number }

function matches(item: Item, filter: Filter): boolean {
  const { state } = item.info
  switch (filter) {
    case 'all':
      return true
    case 'paused':
      return state === 'paused' || state === 'queued'
    case 'active':
    case 'completed':
    case 'failed':
      return state === filter
    default:
      return item.type === filter
  }
}

class Store {
  app = $state.raw() as Omit<Snapshot, 'settings' | 'downloads'>
  settings = $state.raw() as Settings

  private items = new Map<number, Item>()
  /** Newest first. */
  list = $state.raw<Item[]>([])

  filter = $state<Filter>('all')
  search = $state('')
  selected = new SvelteSet<number>()
  /** The row that the keyboard is on. */
  current = $state<number | null>(null)

  detailId = $state<number | null>(null)
  details = $state.raw<Details | null>(null)

  panel = $state.raw<Panel | null>(null)
  toasts = $state.raw<Toast[]>([])
  private lastToast = 0

  visible = $derived.by(() => {
    const words = this.search.toLowerCase().split(/\s+/).filter(Boolean)
    return this.list.filter((item) => {
      if (!matches(item, this.filter)) return false
      if (!words.length) return true
      const text = `${item.info.name} ${host(item.info.url)}`.toLowerCase()
      return words.every((word) => text.includes(word))
    })
  })

  counts = $derived.by(() => {
    const counts = new Map<Filter, number>()
    const add = (filter: Filter) => counts.set(filter, (counts.get(filter) ?? 0) + 1)
    for (const item of this.list) {
      const { state } = item.info
      add('all')
      add(state === 'queued' ? 'paused' : state)
      add(item.type)
    }
    return counts
  })

  speed = $derived.by(() => this.list.reduce((sum, i) => sum + (i.active ? i.speed : 0), 0))

  get(id: number | null): Item | undefined {
    // Reading the list makes callers notice when the item is added or removed.
    void this.list
    return id === null ? undefined : this.items.get(id)
  }

  async start() {
    // First listen, then ask: what happens in between must not get lost.
    const waiting: Update[] = []
    let deliver = (update: Update): void => {
      waiting.push(update)
    }
    await events.update((update) => deliver(update))
    await events.settings((settings) => this.app && this.useSettings(settings))
    await this.reload()
    deliver = (update) => this.receive(update)
    waiting.forEach(deliver)
  }

  private async reload() {
    const { settings, downloads, ...app } = await api.snapshot()
    this.app = app
    this.useSettings(settings)
    this.items = new Map(downloads.map((d) => [d.id, new Item(d)]))
    this.sort()
    if (this.detailId !== null) await this.openDetails(this.detailId)
  }

  useSettings(settings: Settings) {
    this.settings = settings
    setLanguage(settings.language === 'system' ? this.app.systemLanguage : settings.language)
  }

  private sort() {
    this.list = [...this.items.values()].sort((a, b) => b.id - a.id)
  }

  receive(update: Update) {
    if (update.reload) {
      void this.run(() => this.reload())
      return
    }
    let structure = false
    for (const info of update.changed) {
      const item = this.items.get(info.id)
      if (item) {
        this.announce(item.info, info)
        item.update(info)
      } else {
        this.items.set(info.id, new Item(info))
        structure = true
      }
    }
    for (const id of update.removed) {
      structure = this.items.delete(id) || structure
      this.selected.delete(id)
      if (this.current === id) this.current = null
      if (this.detailId === id) this.closeDetails()
    }
    if (structure) this.sort()
    for (const p of update.progress) {
      const item = this.items.get(p.id)
      if (!item?.active) continue
      item.downloaded = p.downloaded
      item.total = p.total
      item.speed = p.speed
      item.connections = p.connections
      item.remaining = p.remaining
    }
    this.receiveDetails(update)
  }

  private receiveDetails({ detail, speeds }: Update) {
    const details = this.details
    if (!details) return
    const next = { ...details }
    if (detail?.id === details.id) {
      if (detail.segments.length) next.segments = detail.segments
      next.interfaces = detail.interfaces
      next.playable = detail.playable
      if (detail.log.length) next.log = [...details.log, ...detail.log].slice(-200)
    }
    const speed = speeds?.[details.id]
    if (speed !== undefined) next.speeds = [...details.speeds, speed].slice(-HISTORY)
    this.details = next
  }

  /** The program shows Windows notifications only while this window is not in front. */
  private announce(before: Download, after: Download) {
    if (before.state === after.state || !document.hasFocus()) return
    if (after.state === 'completed') {
      this.toast({ kind: 'good', text: t('toast.completed', { name: after.name }), open: after.id })
    } else if (after.state === 'failed') {
      this.toast({
        kind: 'bad',
        text: t('toast.failed', { name: after.name }),
        detail: after.error ? this.explain(after.error) : undefined,
      })
    }
  }

  toast(toast: Omit<Toast, 'id'>) {
    const id = ++this.lastToast
    this.toasts = [...this.toasts.slice(-3), { ...toast, id }]
    setTimeout(() => this.dismiss(id), toast.kind === 'bad' ? 9000 : 5000)
  }

  dismiss(id: number) {
    this.toasts = this.toasts.filter((toast) => toast.id !== id)
  }

  explain(failure: Failure): string {
    const key = `error.${failure.kind}`
    return t(has(key) ? key : 'error.internal')
  }

  /** Does something and tells the user if it fails. Returns whether it worked. */
  async run(action: () => Promise<unknown>): Promise<boolean> {
    try {
      await action()
      return true
    } catch (error) {
      const failure = asFailure(error)
      console.error(failure)
      this.toast({ kind: 'bad', text: this.explain(failure), detail: failure.message })
      return false
    }
  }

  async openDetails(id: number) {
    this.detailId = id
    if (this.details?.id !== id) this.details = null
    await this.run(async () => {
      const details = await api.details(id)
      // The user may have moved on while this was on its way.
      if (this.detailId === id) this.details = details
    })
  }

  closeDetails() {
    this.detailId = null
    this.details = null
    void this.run(api.unwatch)
  }

  select(id: number, mode: 'only' | 'toggle' | 'range' = 'only') {
    if (mode === 'toggle') {
      if (!this.selected.delete(id)) this.selected.add(id)
    } else if (mode === 'range' && this.current !== null) {
      const ids = this.visible.map((i) => i.id)
      const [a, b] = [ids.indexOf(this.current), ids.indexOf(id)].sort((x, y) => x - y)
      if (a !== undefined && b !== undefined && a >= 0) {
        this.selected.clear()
        ids.slice(a, b + 1).forEach((i) => this.selected.add(i))
        return
      }
    } else {
      this.selected.clear()
      this.selected.add(id)
    }
    this.current = id
    if (this.detailId !== null && mode === 'only') void this.openDetails(id)
  }

  selectAll() {
    this.visible.forEach((item) => this.selected.add(item.id))
  }

  /** The item itself, or the whole selection if it is part of it. */
  targets(id: number): number[] {
    return this.selected.has(id) ? [...this.selected] : [id]
  }

  toggle(ids: number[]) {
    const items = ids.flatMap((id) => this.items.get(id) ?? [])
    const active = items.filter((i) => i.active).map((i) => i.id)
    const idle = items.filter((i) => !i.active && i.info.state !== 'completed').map((i) => i.id)
    return this.run(() => (active.length ? api.pause(active) : api.start(idle)))
  }

  /** What Enter and a double click do. */
  activate(id: number) {
    const item = this.items.get(id)
    if (item?.info.state === 'completed') void this.run(() => api.openFile(id))
    else if (this.detailId === id) this.closeDetails()
    else void this.openDetails(id)
  }

  async copyLink(id: number) {
    const item = this.items.get(id)
    if (!item) return
    if (await this.run(() => navigator.clipboard.writeText(item.info.url))) {
      this.toast({ kind: 'info', text: t('toast.linkCopied') })
    }
  }

  async saveSettings(change: Partial<Settings>): Promise<boolean> {
    return this.run(() => api.saveSettings({ ...this.settings, ...change }))
  }

  async addFromClipboard() {
    const url = await api.clipboardUrl().catch(() => null)
    this.panel = { name: 'add', url: url ?? '' }
  }
}

export const store = new Store()
