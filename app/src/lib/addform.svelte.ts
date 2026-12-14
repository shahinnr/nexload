// What the dialog and the small window for adding links have in common.

import { api, asFailure } from './api'
import type { Failure, FileInfo, ZipEntry } from './types'

export class AddForm {
  url = $state('')
  directory = $state('')
  /** Empty means the name that the server suggests. */
  name = $state('')
  mirrors = $state('')
  checksum = $state('')
  sequential = $state(false)

  checking = $state(false)
  file = $state.raw<FileInfo | null>(null)
  failure = $state.raw<Failure | null>(null)

  /** The files of an archive, once the user wants to choose. */
  entries = $state.raw<ZipEntry[] | null>(null)
  loadingEntries = $state(false)
  chosen = $state.raw<ReadonlySet<string>>(new Set())

  busy = $state(false)
  valid = $derived(/^https?:\/\/[^\s/]+/i.test(this.url.trim()) && this.directory !== '')

  private timer: ReturnType<typeof setTimeout> | undefined
  /** Answers to older questions are ignored. */
  private question = 0

  constructor(directory: string, url = '') {
    this.directory = directory
    if (url) this.setUrl(url, 0)
  }

  setUrl(url: string, delay = 400) {
    this.url = url
    this.file = null
    this.failure = null
    this.entries = null
    this.chosen = new Set()
    this.checking = false
    clearTimeout(this.timer)
    const question = ++this.question
    if (!this.valid) return
    this.checking = true
    this.timer = setTimeout(async () => {
      try {
        const file = await api.probe(this.url.trim())
        if (question === this.question) this.file = file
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
    const folder = await api.pickFolder(this.directory)
    if (folder) this.directory = folder
  }

  /** Returns whether it worked. */
  async submit(start: boolean): Promise<boolean> {
    if (!this.valid || this.busy) return false
    const request = {
      url: this.url.trim(),
      directory: this.directory,
      fileName: this.name.trim() || null,
      mirrors: this.mirrors.split(/\s+/).filter(Boolean),
      checksum: this.checksum.trim() || null,
      sequential: this.sequential,
      start,
    }
    this.busy = true
    try {
      if (this.entries) await api.addFromZip(request, [...this.chosen])
      else await api.add(request)
      return true
    } catch (error) {
      this.failure = asFailure(error)
      return false
    } finally {
      this.busy = false
    }
  }
}
