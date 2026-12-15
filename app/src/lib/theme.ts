// The colour that the user chooses. Only its hue and strength come from them; the lightness
// belongs to the roles in `app.css`, so that texts stay readable with every colour.

import type { Settings } from './types'

/** Hue and chroma in OKLCH. */
export const presets = {
  indigo: [270, 0.21],
  blue: [255, 0.18],
  teal: [195, 0.1],
  green: [150, 0.15],
  amber: [75, 0.13],
  orange: [48, 0.16],
  red: [25, 0.2],
  pink: [355, 0.2],
  violet: [302, 0.21],
  graphite: [265, 0.02],
} as const satisfies Record<string, readonly [number, number]>

export type Preset = keyof typeof presets
export const presetNames = Object.keys(presets) as Preset[]

export const isPreset = (color: string): color is Preset => color in presets

type Triple = [number, number, number]

/** Linear light, where 0 to 1 is what a screen can show. */
export function toLinear(lightness: number, chroma: number, hue: number): Triple {
  const angle = (hue * Math.PI) / 180
  const [a, b] = [chroma * Math.cos(angle), chroma * Math.sin(angle)]
  const l = (lightness + 0.3963377774 * a + 0.2158037573 * b) ** 3
  const m = (lightness - 0.1055613458 * a - 0.0638541728 * b) ** 3
  const s = (lightness - 0.0894841775 * a - 1.291485548 * b) ** 3
  return [
    4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
    -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
    -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s,
  ]
}

/** Hue and chroma of a colour such as "#6750a4". */
export function fromHex(hex: string): [number, number] {
  const [r, g, b] = [1, 3, 5].map((at) => {
    const value = parseInt(hex.slice(at, at + 2), 16) / 255
    return value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4
  }) as Triple
  const l = Math.cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b)
  const m = Math.cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b)
  const s = Math.cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b)
  const x = 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s
  const y = 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s
  return [((Math.atan2(y, x) * 180) / Math.PI + 360) % 360, Math.hypot(x, y)]
}

/** As much of this chroma as a screen can show. Beyond that, hue and lightness would change. */
export function within(lightness: number, chroma: number, hue: number): number {
  const fits = (c: number) =>
    toLinear(lightness, c, hue).every((v) => v >= -0.0001 && v <= 1.0001)
  if (fits(chroma)) return chroma
  let [low, high] = [0, chroma]
  while (high - low > 0.001) {
    const middle = (low + high) / 2
    if (fits(middle)) low = middle
    else high = middle
  }
  return low
}

/** The lightness of the accent in `app.css`: deep on light surfaces and for fills, or bright. */
export const DEEP = [0.49, 0.56] as const
export const BRIGHT = 0.76

/** The values for `app.css`. */
export function colorsOf(color: string): { hue: number; deep: number; bright: number } {
  const [hue, chroma] = isPreset(color) ? presets[color] : fromHex(color)
  return {
    hue,
    deep: Math.min(...DEEP.map((lightness) => within(lightness, chroma, hue))),
    bright: within(BRIGHT, Math.min(chroma, 0.13), hue),
  }
}

/** The colour as it looks on a button, for choosing it. */
export function sample(color: string): string {
  const { hue, deep } = colorsOf(color)
  return `oklch(0.54 ${deep} ${hue})`
}

/** How much of the window's own colour the clearest glass keeps, in percent, so that texts
 *  stay readable in front of anything. */
const CLEAREST = 45

export const density = (transparency: number) => 100 - (transparency * (100 - CLEAREST)) / 100

/** Sets what the rules in `app.css` ask for. */
export function applyTheme(
  { theme, color, tint, background, transparency }: Settings,
  { backdrops, dark }: { backdrops: boolean; dark: boolean },
  root = document.documentElement,
) {
  root.dataset.theme = theme === 'system' ? (dark ? 'dark' : 'light') : theme
  root.dataset.background = backdrops ? background : 'solid'
  const { hue, deep, bright } = colorsOf(color)
  root.style.setProperty('--hue', hue.toFixed(1))
  root.style.setProperty('--deep', deep.toFixed(3))
  root.style.setProperty('--bright', bright.toFixed(3))
  // Grey has no colour to give.
  root.style.setProperty('--tint', tint && deep > 0.03 ? '1' : '0')
  root.style.setProperty('--density', `${density(transparency)}%`)
}
