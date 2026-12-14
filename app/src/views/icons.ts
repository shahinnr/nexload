import Archive from '@lucide/svelte/icons/archive'
import AppWindow from '@lucide/svelte/icons/app-window'
import Clapperboard from '@lucide/svelte/icons/clapperboard'
import File from '@lucide/svelte/icons/file'
import FileText from '@lucide/svelte/icons/file-text'
import Music from '@lucide/svelte/icons/music'
import Tag from '@lucide/svelte/icons/tag'

const icons: Record<string, typeof File> = {
  compressed: Archive,
  documents: FileText,
  music: Music,
  video: Clapperboard,
  programs: AppWindow,
  other: File,
}

/** Categories that the user made share one icon. */
export function categoryIcon(id: string): typeof File {
  return icons[id] ?? Tag
}
