import { expect, test } from 'vitest'
import { byExtension, extension, join } from './files'

test('the first category with an extension wins', () => {
  const category = (id: string, extensions: string[]) => ({ id, name: null, extensions, folder: '' })
  const types = byExtension([category('a', ['ZIP', 'mp4']), category('b', ['mp4', 'mkv'])])
  expect([...types]).toEqual([
    ['zip', 'a'],
    ['mp4', 'a'],
    ['mkv', 'b'],
  ])
  expect(['Film.MKV', 'zip', 'a.tar.gz'].map(extension)).toEqual(['mkv', '', 'gz'])
})

test('folders are below the download folder or full paths', () => {
  expect(join('C:\\Downloads\\', 'Video')).toBe('C:\\Downloads\\Video')
  expect(join('C:\\Downloads', '')).toBe('C:\\Downloads')
  expect(join('C:\\Downloads', 'E:\\Films')).toBe('E:\\Films')
  expect(join('C:\\Downloads', '\\\\server\\films')).toBe('\\\\server\\films')
})
