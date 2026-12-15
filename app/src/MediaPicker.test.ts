// @vitest-environment happy-dom
// The window for videos, on top of the made-up program in `lib/mock.ts`.
import { flushSync, mount } from 'svelte'
import { beforeAll, expect, test, vi } from 'vitest'
import { api } from './lib/api'
import { store } from './lib/store.svelte'
import MediaPicker from './MediaPicker.svelte'

const label = (text: string) =>
  [...document.querySelectorAll('label')].find((l) => l.textContent.includes(text))!

beforeAll(async () => {
  await store.start()
  mount(MediaPicker, { target: document.body })
  await vi.waitFor(() => expect(document.querySelector('[type=radio]')).toBeTruthy(), 3000)
  flushSync()
})

test('the best quality that most screens can show is chosen at first', () => {
  const checked = document.querySelector('input[type=radio]:checked')!
  expect(checked.closest('label')!.textContent).toContain('1080p60')
})

test('what the user picks is downloaded', async () => {
  const download = vi.spyOn(api, 'downloadMedia')
  label('Persian').querySelector('input')!.click()
  label('720p60').querySelector('input')!.click()
  flushSync()
  document.querySelector('form')!.requestSubmit()
  await vi.waitFor(() => expect(download).toHaveBeenCalled())
  expect(download.mock.lastCall![0]).toMatchObject({ choice: 3, subtitles: [1], start: true })
})

test('sound has no subtitles', async () => {
  const download = vi.spyOn(api, 'downloadMedia')
  await vi.waitFor(() => expect(document.querySelector('button:disabled')).toBeNull())
  label('MP3').querySelector('input')!.click()
  flushSync()
  document.querySelector('form')!.requestSubmit()
  await vi.waitFor(() => expect(download.mock.lastCall![0].choice).toBe(7))
  expect(download.mock.lastCall![0].subtitles).toEqual([])
})
