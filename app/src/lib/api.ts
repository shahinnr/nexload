// Calls to the program. In a normal browser, `pnpm dev` uses made-up data instead.

import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { getCurrentWindow } from '@tauri-apps/api/window'
import type {
  AddRequest,
  Details,
  Failure,
  FileInfo,
  Interface,
  Settings,
  Snapshot,
  Update,
  ZipEntry,
} from './types'

export interface Backend {
  call(command: string, args?: Record<string, unknown>): Promise<unknown>
  on(event: string, handler: (payload: never) => void): Promise<() => void>
  /** Which window this is. */
  label: string
}

export const inApp = '__TAURI_INTERNALS__' in window

const backend: Backend =
  import.meta.env.DEV && !inApp
    ? (await import('./mock')).mock
    : {
        call: invoke,
        on: (event, handler) => listen(event, (e) => handler(e.payload as never)),
        label: getCurrentWindow().label,
      }

export const label = backend.label

/** Every command fails with a `Failure`. Anything else is a bug in the page. */
export function asFailure(error: unknown): Failure {
  if (typeof error === 'object' && error !== null && 'kind' in error && 'message' in error) {
    return error as Failure
  }
  return { kind: 'internal', message: String(error) }
}

const call = <T>(command: string, args?: Record<string, unknown>) =>
  backend.call(command, args) as Promise<T>

export const api = {
  snapshot: () => call<Snapshot>('snapshot'),
  probe: (url: string) => call<FileInfo>('probe', { url }),
  add: (request: AddRequest) => call<number>('add_download', { request }),
  zipEntries: (url: string) => call<ZipEntry[]>('zip_entries', { url }),
  addFromZip: (request: AddRequest, names: string[]) =>
    call<number[]>('add_from_zip', { request, names }),
  start: (ids: number[]) => call<void>('start', { ids }),
  pause: (ids: number[]) => call<void>('pause', { ids }),
  startAll: () => call<void>('start_all'),
  pauseAll: () => call<void>('pause_all'),
  restart: (id: number) => call<void>('restart', { id }),
  remove: (ids: number[], deleteFiles: boolean) => call<void>('remove', { ids, deleteFiles }),
  openFile: (id: number) => call<void>('open_file', { id }),
  openFolder: (id: number) => call<void>('open_folder', { id }),
  openLogs: () => call<void>('open_logs'),
  details: (id: number) => call<Details>('details', { id }),
  unwatch: () => call<void>('watch', { id: null }),
  setSpeedLimit: (id: number, limit: number | null) =>
    call<void>('set_speed_limit', { id, limit }),
  setConnections: (id: number, connections: number | null) =>
    call<void>('set_connections', { id, connections }),
  setSequential: (id: number, sequential: boolean) =>
    call<void>('set_sequential', { id, sequential }),
  setChecksum: (id: number, checksum: string | null) =>
    call<void>('set_checksum', { id, checksum }),
  addMirror: (id: number, url: string) => call<void>('add_mirror', { id, url }),
  refreshLink: (id: number, url: string) => call<void>('refresh_link', { id, url }),
  interfaces: () => call<Interface[]>('interfaces'),
  saveSettings: (settings: Settings) => call<void>('save_settings', { settings }),
  pickFolder: (current: string) => call<string | null>('pick_folder', { current }),
  clipboardUrl: () => call<string | null>('clipboard_url'),
  closeQuickAdd: () => call<void>('close_quick_add'),
  placeMaximizeButton: (place: { right: number; top: number; width: number; height: number }) =>
    call<void>('place_maximize_button', place),
}

export const events = {
  update: (handler: (update: Update) => void) => backend.on('update', handler),
  settings: (handler: (settings: Settings) => void) => backend.on('settings', handler),
  reopened: (handler: () => void) => backend.on('reopened', handler),
  maximizeButton: (handler: (pointer: 'over' | 'down' | 'away') => void) =>
    backend.on('maximize-button', handler),
}
