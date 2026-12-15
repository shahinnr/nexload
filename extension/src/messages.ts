// What we say to the program, and what it answers. The Rust side is `crates/ipc`.

export const version = 1

export type Browser = 'chrome' | 'edge' | 'firefox'

export interface FileHint {
  name: string | null
  /** In bytes. */
  size: number | null
}

export interface Address {
  url: string
  cookies: string | null
  authorization: string | null
}

export interface Link extends FileHint {
  /** What the user clicked, and where redirects led last, if that is different. */
  addresses: Address[]
  page: string | null
  referrer: string | null
  userAgent: string | null
}

/** A page with videos or sound. */
export interface MediaPage {
  /** `null` if the user has chosen one of the files. */
  page: Address | null
  title: string | null
  userAgent: string | null
  /** As in the header `Accept-Language`. */
  languages: string | null
  /** How long the video is that the user means. */
  seconds: number | null
  /** The most likely one first. */
  found: MediaFile[]
}

/** A file or a playlist. */
export interface MediaFile extends Address {
  referrer: string | null
  origin: string | null
  /** Lines of the picture. */
  height: number | null
}

export type Ask =
  | { ask: 'hello'; extension: string }
  | { ask: 'expecting'; file: FileHint }
  /** The user wants this, so any problem is worth showing. */
  | { ask: 'download'; link: Link }
  /** We have begun this, and go on unless the answer is "done". */
  | { ask: 'takeOver'; link: Link }
  | { ask: 'batch'; links: Link[]; queue: number | null }
  /** The user wants a video and will choose its quality in the program. */
  | { ask: 'media'; media: MediaPage }
  | { ask: 'excludeSite'; site: string; excluded: boolean }
  | { ask: 'open' }

export type BypassKey = 'alt' | 'ctrl' | 'shift' | 'none'

export interface Category {
  id: string
  /** `null` for those with a translated name. */
  name: string | null
  types: string[]
}

export interface Rules {
  enabled: boolean
  /** `null` means all. */
  types: string[] | null
  minSize: number
  excluded: string[]
  bypassKey: BypassKey
  /** Show a button on videos. */
  videoButton: boolean
  categories: Category[]
}

export interface Status {
  app: string
  /** One of `languages`, or one that only a newer program knows. */
  language: string
  rules: Rules
  queues: { id: number; name: string }[]
}

export type Reason =
  | 'notRunning'
  | 'oldExtension'
  | 'oldApp'
  | 'invalid'
  | 'internal'
  /** The browser does not find the native host. The program never sends this. */
  | 'notInstalled'

export type Answer =
  | { answer: 'done' }
  | { answer: 'added'; added: number; skipped: number }
  | { answer: 'expected'; expected: boolean }
  /** The program cannot get the file. */
  | { answer: 'declined' }
  | { answer: 'failed'; reason: Reason; message: string }

export type Reply = Answer & { version: number; status: Status | null }
