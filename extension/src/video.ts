// The button that appears on a video while the mouse moves over it.

import { api, fromChromeStore } from './browser'
import { direction } from './languages'
import { isExcluded, mayOfferVideos } from './rules'
import { state, onChange, type State } from './state'

/** Smaller videos are decoration or previews. */
const smallest = { width: 200, height: 110 }
const gap = 12
const stay = 2500

let known: Pick<State, 'status' | 'paused' | 'labels'> = { status: null, paused: false, labels: null }
/** The user wants no button on this page. */
let dismissed = false

function isWanted(): boolean {
  const { status, paused, labels } = known
  if (dismissed || paused || !labels || !status) return false
  // Programs from before this button do not mention it.
  return status.rules.videoButton === true && !isExcluded(status.rules, location.hostname)
}

/** Also those inside other elements' own trees, to which only the event leads. */
function* videos(event: MouseEvent): Iterable<HTMLVideoElement> {
  for (const element of event.composedPath()) {
    if (element instanceof HTMLVideoElement) yield element
    if (!(element instanceof ShadowRoot)) continue
    yield* element.querySelectorAll('video')
  }
  yield* document.getElementsByTagName('video')
}

/** Players lie on top of their video, but so do windows that have nothing to do with it. */
function belongsTo(target: Element, video: HTMLVideoElement, box: DOMRect): boolean {
  let around: Node | null = target
  while (around && !around.contains(video)) {
    around = around.parentNode ?? (around as ShadowRoot).host ?? null
  }
  if (!(around instanceof Element)) return around instanceof ShadowRoot
  if (around === video) return true
  if (around === document.body || around === document.documentElement) {
    // Nothing in between says that they belong together, unless the video is the page.
    return box.width >= innerWidth * 0.9 && box.height >= innerHeight * 0.9
  }
  const { width, height } = around.getBoundingClientRect()
  return width <= box.width * 1.5 && height <= box.height * 2
}

function videoAt(event: MouseEvent): HTMLVideoElement | null {
  const target = event.composedPath()[0]
  if (!(target instanceof Element)) return null
  for (const video of videos(event)) {
    const box = video.getBoundingClientRect()
    if (box.width < smallest.width || box.height < smallest.height) continue
    const { clientX: x, clientY: y } = event
    if (x < box.left || x > box.right || y < box.top || y > box.bottom) continue
    if (!video.currentSrc && !video.srcObject && video.readyState === 0) continue
    if (!video.checkVisibility({ opacityProperty: true, visibilityProperty: true })) continue
    if (belongsTo(target, video, box)) return video
  }
  return null
}

// Styles are set one by one: many pages forbid style sheets that are not their own.
type Styles = Partial<Record<string, string>>
function style(element: HTMLElement | SVGElement, styles: Styles) {
  for (const [name, value] of Object.entries(styles)) {
    element.style.setProperty(name, value!, 'important')
  }
}

function icon(path: string): SVGElement {
  const space = 'http://www.w3.org/2000/svg'
  const svg = document.createElementNS(space, 'svg')
  const line = document.createElementNS(space, 'path')
  line.setAttribute('d', path)
  svg.append(line)
  svg.setAttribute('viewBox', '0 0 24 24')
  svg.setAttribute('aria-hidden', 'true')
  style(svg, {
    width: '16px',
    height: '16px',
    fill: 'none',
    stroke: 'currentColor',
    'stroke-width': '2',
    'stroke-linecap': 'round',
    'stroke-linejoin': 'round',
    'flex-shrink': '0',
  })
  return svg
}

function button(onclick: () => void, ...content: (Node | string)[]): HTMLButtonElement {
  const element = document.createElement('button')
  element.type = 'button'
  // Keys belong to the player. The popup offers the same for those without a mouse.
  element.tabIndex = -1
  element.append(...content)
  style(element, {
    all: 'unset',
    display: 'flex',
    'align-items': 'center',
    gap: '7px',
    height: '100%',
    'box-sizing': 'border-box',
    padding: '0 10px',
    cursor: 'pointer',
    'border-radius': '9px',
  })
  const paint = (color: string) => style(element, { background: color })
  element.addEventListener('mouseenter', () => paint('rgb(255 255 255 / 0.16)'))
  element.addEventListener('mouseleave', () => paint('transparent'))
  element.addEventListener('click', (event) => {
    // Pages must not be able to click for the user.
    if (event.isTrusted) onclick()
  })
  return element
}

class VideoButton {
  private host = document.createElement('div')
  private label = document.createElement('span')
  private close: HTMLButtonElement
  private video: HTMLVideoElement | null = null
  private timer: ReturnType<typeof setTimeout> | undefined
  private isOver = false

  constructor() {
    const { host } = this
    // Above everything, even above a player that fills the screen.
    host.popover = 'manual'
    style(host, {
      all: 'initial',
      position: 'fixed',
      inset: 'auto',
      margin: '0',
      height: '34px',
      'z-index': '2147483647',
      'user-select': 'none',
    })
    const pill = document.createElement('div')
    style(pill, {
      display: 'flex',
      height: '34px',
      'box-sizing': 'border-box',
      padding: '3px',
      'border-radius': '12px',
      background: 'rgb(24 25 34 / 0.82)',
      color: '#fff',
      'box-shadow': '0 2px 12px rgb(0 0 0 / 0.35), inset 0 0 0 1px rgb(255 255 255 / 0.14)',
      font: "500 13px/1 'Segoe UI Variable Text', 'Segoe UI', system-ui, sans-serif",
      'white-space': 'nowrap',
    })
    const download = button(
      () => this.choose(),
      icon('M12 4v11m0 0 4.5-4.5M12 15l-4.5-4.5M5 19.5h14'),
      this.label,
    )
    this.close = button(() => this.dismiss(), icon('M7 7l10 10M17 7 7 17'))
    style(this.close, { padding: '0 6px', opacity: '0.75' })
    pill.append(download, this.close)
    host.attachShadow({ mode: 'closed' }).append(pill)
    host.addEventListener('mouseenter', () => {
      this.isOver = true
      clearTimeout(this.timer)
    })
    host.addEventListener('mouseleave', () => {
      this.isOver = false
      this.leaveIn(stay)
    })
    // The player must not take our clicks for its own, such as "pause".
    for (const name of ['pointerdown', 'pointerup', 'mousedown', 'mouseup', 'click', 'dblclick']) {
      host.addEventListener(name, (event) => event.stopPropagation())
    }
  }

  isPart(event: Event): boolean {
    return event.composedPath().includes(this.host)
  }

  show(video: HTMLVideoElement) {
    const isNew = video !== this.video || !this.host.isConnected || this.isLeaving
    if (isNew) {
      const { download, hide, language } = known.labels!
      this.label.textContent = download
      this.close.title = hide
      this.close.ariaLabel = hide
      this.host.dir = direction(language)
      this.video = video
      if (!this.host.isConnected) document.documentElement.append(this.host)
      // Once more, so that it is above what has come in the meantime.
      if (this.host.matches(':popover-open')) this.host.hidePopover()
      style(this.host, { display: 'block' })
      this.host.showPopover()
      this.place(video)
    }
    this.leaveIn(stay)
  }

  /** In a corner without buttons of the player, if there is one. */
  private place(video: HTMLVideoElement) {
    const box = video.getBoundingClientRect()
    const { width, height } = this.host.getBoundingClientRect()
    const top = Math.max(box.top, 0) + gap
    const left = Math.max(box.left, 0) + gap
    const right = Math.min(box.right, document.documentElement.clientWidth) - gap - width
    const places = [
      [right, top],
      [left, top],
      [right, top + height + gap * 2],
    ] as const
    // It must not find itself.
    style(this.host, { visibility: 'hidden' })
    const isFree = ([x, y]: readonly [number, number]) =>
      [0, 0.5, 1].every((part) => {
        const below = document.elementFromPoint(x + width * part, y + height / 2)
        const control = below?.closest('button, a, input, [role=button]')
        // Some players put one large button over the whole video.
        return !control || control.getBoundingClientRect().width > box.width * 0.7
      })
    const [x, y] = places.find(isFree) ?? places[0]
    style(this.host, { left: `${x}px`, top: `${y}px`, visibility: 'visible' })
  }

  private isLeaving = false

  leaveIn(milliseconds: number) {
    clearTimeout(this.timer)
    this.isLeaving = false
    if (!this.isOver) this.timer = setTimeout(() => this.leave(), milliseconds)
  }

  leave() {
    clearTimeout(this.timer)
    this.isLeaving = true
    this.isOver = false
    if (this.host.isConnected) {
      style(this.host, { display: 'none' })
      this.host.remove()
    }
  }

  private choose() {
    const { video } = this
    if (!video) return
    const message = {
      video: {
        url: video.currentSrc,
        seconds: Number.isFinite(video.duration) ? video.duration : null,
        height: video.videoHeight,
      },
    }
    this.leave()
    // Fails after the extension was updated, until the page is loaded again.
    api.runtime.sendMessage(message).catch(() => {
      dismissed = true
    })
  }

  private dismiss() {
    dismissed = true
    this.leave()
  }
}

export function watchVideos(): void {
  if (!mayOfferVideos(location.hostname, fromChromeStore)) return
  const follow = (change: Partial<State>) => {
    known = { ...known, ...change }
    if (!isWanted()) shown?.leave()
  }
  let shown: VideoButton | null = null
  void state().then(follow)
  onChange(follow)

  let next = 0
  window.addEventListener(
    'mousemove',
    (event) => {
      // Looking a few times per second is enough, and costs nothing.
      if (!event.isTrusted || event.timeStamp < next) return
      next = event.timeStamp + 120
      if (shown?.isPart(event) || !isWanted()) return
      const video = videoAt(event)
      if (video) (shown ??= new VideoButton()).show(video)
      else shown?.leaveIn(300)
    },
    { capture: true, passive: true },
  )
  window.addEventListener('scroll', () => shown?.leave(), { capture: true, passive: true })
  document.addEventListener('fullscreenchange', () => shown?.leave())
}
