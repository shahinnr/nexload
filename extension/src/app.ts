// The connection to the program, through its native host.

import { api, browser } from './browser'
import { version, type Ask, type Reason, type Reply } from './messages'
import { remember } from './state'

const host = 'app.nexload.host'

export class AppError extends Error {
  constructor(
    readonly reason: Reason,
    message: string,
  ) {
    super(message)
  }
}

type Good = Exclude<Reply, { answer: 'failed' }>

/** One conversation. The browser starts a small program for it, which ends with `close`. */
export class App {
  private port = api.runtime.connectNative(host)
  private waiting: ((reply: Reply | AppError) => void) | null = null
  private lost: AppError | null = null

  constructor() {
    this.port.onMessage.addListener((reply: Reply) => this.answer(reply))
    this.port.onDisconnect.addListener((port) => {
      // Firefox has its own place for the reason.
      const { error } = port as { error?: { message: string } }
      const message = error?.message ?? api.runtime.lastError?.message ?? 'disconnected'
      this.lost = new AppError('notInstalled', message)
      this.answer(this.lost)
    })
  }

  private answer(reply: Reply | AppError) {
    this.waiting?.(reply)
    this.waiting = null
  }

  /** Starts the program if it is not running and `wake` is set. */
  async ask(ask: Ask, wake: boolean): Promise<Good> {
    const reply = await new Promise<Reply | AppError>((resolve) => {
      if (this.lost) return resolve(this.lost)
      this.waiting = resolve
      this.port.postMessage({ version, browser, wake, ...ask })
    })
    if (reply instanceof AppError) {
      await remember({ problem: reply.reason })
      throw reply
    }
    if (reply.answer === 'failed') {
      await remember({ problem: reply.reason })
      throw new AppError(reply.reason, reply.message)
    }
    await remember({ problem: null, ...(reply.status && { status: reply.status }) })
    return reply
  }

  close() {
    this.port.disconnect()
  }
}

/** Holds a conversation and ends it. */
export async function withApp<T>(talk: (app: App) => Promise<T>): Promise<T> {
  const app = new App()
  try {
    return await talk(app)
  } finally {
    app.close()
  }
}
