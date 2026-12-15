// Calls to the program. In a normal browser, `pnpm dev` uses made-up data instead.

import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { getCurrentWindow } from '@tauri-apps/api/window'
import type {
  AddRequest,
  Batch,
  Browser,
  Component,
  Countdown,
  Day,
  Details,
  Duplicate,
  Failure,
  FileInfo,
  Handoff,
  InstallProgress,
  Interface,
  Media,
  MediaRequest,
  Place,
  Queue,
  QueueSettings,
  Settings,
  Snapshot,
  Statistics,
  Update,
  UpdateState,
  Wish,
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
  probe: (url: string, handoff: number | null = null) =>
    call<FileInfo>('probe', { url, handoff }),
  add: (request: AddRequest) => call<number>('add_download', { request }),
  /** `suggested` is the name that the server gives the file. */
  findDuplicate: (url: string, place: Place, suggested: string) =>
    call<Duplicate | null>('find_duplicate', { url, place, suggested }),
  parseLinks: (text: string) => call<string[]>('parse_links', { text }),
  pickLinkFile: () => call<string | null>('pick_link_file'),
  addBatch: (batch: Batch) => call<{ added: number; skipped: number }>('add_batch', { batch }),
  zipEntries: (url: string) => call<ZipEntry[]>('zip_entries', { url }),
  addFromZip: (request: AddRequest, names: string[]) =>
    call<number[]>('add_from_zip', { request, names }),
  start: (ids: number[]) => call<void>('start', { ids }),
  /** Whatever the queue says. */
  startNow: (ids: number[]) => call<void>('start_now', { ids }),
  pause: (ids: number[]) => call<void>('pause', { ids }),
  startAll: () => call<void>('start_all'),
  pauseAll: () => call<void>('pause_all'),
  restart: (id: number) => call<void>('restart', { id }),
  remove: (ids: number[], deleteFiles: boolean) => call<void>('remove', { ids, deleteFiles }),
  addQueue: (queue: QueueSettings) => call<number>('add_queue', { queue }),
  changeQueue: (id: number, queue: QueueSettings) => call<void>('change_queue', { id, queue }),
  removeQueue: (id: number) => call<void>('remove_queue', { id }),
  runQueue: (id: number, run: boolean) => call<void>('run_queue', { id, run }),
  setQueue: (ids: number[], queue: number) => call<void>('set_queue', { ids, queue }),
  setPlace: (ids: number[], first: boolean) => call<void>('set_place', { ids, first }),
  cancelCountdown: () => call<void>('cancel_countdown'),
  statistics: (since: Day) => call<Statistics>('statistics', { since }),
  openFile: (id: number) => call<void>('open_file', { id }),
  /** Opens the part of a file that is there already. */
  play: (id: number) => call<void>('play', { id }),
  /** Opens the page in the browser that a download came from. */
  openPage: (id: number) => call<void>('open_page', { id }),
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
  nextHandoff: () => call<Handoff | null>('next_handoff'),
  /** The window stays for the next handoff if there is one. */
  closeQuickAdd: (handoff: number | null) => call<void>('close_quick_add', { handoff }),
  /** Opens the window for videos. */
  lookForMedia: (url: string) => call<void>('look_for_media', { url }),
  nextMedia: () => call<Wish | null>('next_media'),
  inspectMedia: (id: number) => call<Media>('inspect_media', { id }),
  downloadMedia: (request: MediaRequest) => call<number>('download_media', { request }),
  closeMedia: () => call<void>('close_media'),
  components: () => call<Component[]>('components_state'),
  checkComponents: () => call<void>('check_components'),
  /** Updates one, or installs all that are missing. */
  installComponents: (update: Component['id'] | null) =>
    call<void>('install_components', { update }),
  /** Whether the program starts together with Windows. */
  autostart: () => call<boolean>('autostart'),
  setAutostart: (on: boolean) => call<void>('set_autostart', { on }),
  updateState: () => call<UpdateState>('update_state'),
  checkUpdate: () => call<UpdateState>('check_update'),
  /** Ends the program if it works. */
  installUpdate: () => call<void>('install_update'),
  browsers: () => call<Browser[]>('browsers'),
  openExtension: (browser: Browser['id']) => call<void>('open_extension', { browser }),
  openStore: (browser: Browser['id']) => call<void>('open_store', { browser }),
  /** Opens the page of a download, and gives it the next fitting link from the browser. */
  awaitLink: (id: number) => call<void>('await_link', { id }),
  stopAwaitingLink: () => call<void>('stop_awaiting_link'),
  placeMaximizeButton: (place: { right: number; top: number; width: number; height: number }) =>
    call<void>('place_maximize_button', place),
}

export const events = {
  update: (handler: (update: Update) => void) => backend.on('update', handler),
  settings: (handler: (settings: Settings) => void) => backend.on('settings', handler),
  queues: (handler: (queues: Queue[]) => void) => backend.on('queues', handler),
  countdown: (handler: (countdown: Countdown | null) => void) => backend.on('countdown', handler),
  browsers: (handler: (browsers: Browser[]) => void) => backend.on('browsers', handler),
  components: (handler: (components: Component[]) => void) => backend.on('components', handler),
  installing: (handler: (progress: InstallProgress) => void) =>
    backend.on('installing', handler),
  updateFound: (handler: (state: UpdateState) => void) => backend.on('update-found', handler),
  reopened: (handler: () => void) => backend.on('reopened', handler),
  maximizeButton: (handler: (pointer: 'over' | 'down' | 'away') => void) =>
    backend.on('maximize-button', handler),
}
