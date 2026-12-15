// The programs that help with videos: what is installed, and installing the rest.

import { api, asFailure, events } from './api'
import type { Component, Failure, InstallProgress } from './types'

export class Components {
  list = $state.raw<Component[]>([])
  /** The one that is being updated, or "all" while missing ones are installed. */
  busy = $state<Component['id'] | 'all' | null>(null)
  progress = $state.raw<InstallProgress | null>(null)
  failure = $state.raw<Failure | null>(null)
  missing = $derived(this.list.some((component) => !component.version))

  /** Follows the news from the program until the returned function is called. */
  listen(): () => void {
    void this.load()
    const stops = [
      events.components((list) => (this.list = list)),
      events.installing((progress) => (this.progress = progress)),
    ]
    return () => stops.forEach((stop) => void stop.then((f) => f()))
  }

  async load() {
    try {
      this.list = await api.components()
    } catch (error) {
      this.failure = asFailure(error)
    }
  }

  /** Installs what is missing, or updates one. Returns whether it worked. */
  async install(update: Component['id'] | null = null): Promise<boolean> {
    if (this.busy) return false
    this.busy = update ?? 'all'
    this.failure = null
    try {
      await api.installComponents(update)
      return true
    } catch (error) {
      this.failure = asFailure(error)
      return false
    } finally {
      this.busy = null
      this.progress = null
    }
  }
}
