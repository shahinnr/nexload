// What the dialog and the small window for adding links have in common.

import { api, asFailure } from './api'
import { join } from './files'
import { store } from './store.svelte'
import type { After, Duplicate, Failure, FileInfo, ZipEntry } from './types'

/** Where files go if the user does not say. */
export function automaticFolder(category: string): string {
  const { downloadFolder } = store.settings
  return join(downloadFolder, store.category(category)?.folder ?? '')
}

export class AddForm {
  url = $state('')
  /** Empty means the folder of the category. */
  directory = $state('')
  /** Empty means the one that fits the file. */
  category = $state('')
  queue = $state(store.queues[0]!.id)
  /** Empty means the name that the server suggests. */
  name = $state('')
  mirrors = $state('')
  checksum = $state('')
  sequential = $state(false)
  /** `null` follows the settings. */
  after = $state.raw<After | null>(null)

  checking = $state(false)
  file = $state.raw<FileInfo | null>(null)
  failure = $state.raw<Failure | null>(null)
  /** A question that the user has to answer first. */
  duplicate = $state.raw<Duplicate | null>(null)

  /** The files of an archive, once the user wants to choose. */
  entries = $state.raw<ZipEntry[] | null>(null)
  loadingEntries = $state(false)
  chosen = $state.raw<ReadonlySet<string>>(new Set())

  busy = $state(false)
  /** The link came from a browser, which the program knows more about. */
  private handoff: number | null = null
  valid = $derived(/^https?:\/\/[^\s/]+/i.test(this.url.trim()))
  /** The name that the file will probably get. */
  fileName = $derived(this.name.trim() || this.file?.name || '')
  fitting = $derived(store.categoryOf(this.fileName))
  folder = $derived.by(() => {
    if (this.directory) return this.directory
    if (this.category) return automaticFolder(this.category)
    return store.settings.sortByType && this.fileName
      ? automaticFolder(this.fitting)
      : store.settings.downloadFolder
  })

  private start = true
  private timer: ReturnType<typeof setTimeout> | undefined
  /** Answers to older questions are ignored. */
  private question = 0

  constructor(url = '') {
    if (url) this.setUrl(url, 0)
  }

  setUrl(url: string, delay = 400, handoff: number | null = null) {
    this.url = url
    this.handoff = handoff
    this.file = null
    this.failure = null
    this.duplicate = null
    this.entries = null
    this.chosen = new Set()
    this.checking = false
    clearTimeout(this.timer)
    const question = ++this.question
    if (!this.valid) return
    this.checking = true
    this.timer = setTimeout(async () => {
      try {
        const file = await api.probe(this.url.trim(), handoff)
        if (question !== this.question) return
        this.file = file
        this.url = file.url
      } catch (error) {
        if (question === this.question) this.failure = asFailure(error)
      } finally {
        if (question === this.question) this.checking = false
      }
    }, delay)
  }

  async listArchive() {
    const question = this.question
    this.loadingEntries = true
    try {
      const entries = (await api.zipEntries(this.url.trim())).filter((e) => !e.folder)
      if (question !== this.question) return
      this.entries = entries
      this.chosen = new Set(entries.filter((e) => !e.problem).map((e) => e.name))
    } catch (error) {
      if (question === this.question) this.failure = asFailure(error)
    } finally {
      this.loadingEntries = false
    }
  }

  async browse() {
    const folder = await api.pickFolder(this.folder)
    if (folder) this.directory = folder
  }

  /**
   * Adds the download, unless there is something like it already: then `duplicate` is set,
   * and `answer` goes on. Returns whether it worked.
   */
  submit(start: boolean): Promise<boolean> {
    this.start = start
    return this.attempt(async () => {
      if (this.entries) {
        // The files of one archive belong together.
        const request = { ...this.request(), directory: this.folder }
        await api.addFromZip(request, [...this.chosen])
        return true
      }
      const { url, directory, category, fileName } = this.request()
      const place = { directory, category, fileName }
      this.duplicate = await api.findDuplicate(url, place, this.fileName)
      if (this.duplicate) return false
      await api.add(this.request())
      return true
    })
  }

  answer(choice: 'rename' | 'overwrite' | 'resume'): Promise<boolean> {
    return this.attempt(async () => {
      const found = this.duplicate!
      if (choice === 'resume') await api.start([found.id!])
      else if (choice === 'rename') await api.add(this.request())
      else {
        const { name: fileName, directory } = found
        await api.add({ ...this.request(), directory, fileName, overwrite: true })
      }
      return true
    })
  }

  private async attempt(action: () => Promise<boolean>): Promise<boolean> {
    if (!this.valid || this.busy) return false
    this.busy = true
    try {
      return await action()
    } catch (error) {
      this.duplicate = null
      this.failure = asFailure(error)
      return false
    } finally {
      this.busy = false
    }
  }

  private request() {
    return {
      url: this.url.trim(),
      handoff: this.handoff,
      directory: this.directory || null,
      category: this.category || null,
      fileName: this.name.trim() || null,
      mirrors: this.mirrors.split(/\s+/).filter(Boolean),
      checksum: this.checksum.trim() || null,
      sequential: this.sequential,
      queue: this.queue,
      overwrite: false,
      after: this.after,
      start: this.start,
    }
  }
}
