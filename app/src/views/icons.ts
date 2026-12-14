import Archive from '@lucide/svelte/icons/archive'
import AppWindow from '@lucide/svelte/icons/app-window'
import Clapperboard from '@lucide/svelte/icons/clapperboard'
import File from '@lucide/svelte/icons/file'
import FileText from '@lucide/svelte/icons/file-text'
import Music from '@lucide/svelte/icons/music'
import type { FileType } from '../lib/files'

export const typeIcons: Record<FileType, typeof File> = {
  compressed: Archive,
  documents: FileText,
  music: Music,
  video: Clapperboard,
  programs: AppWindow,
  other: File,
}
