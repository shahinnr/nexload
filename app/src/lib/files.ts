export type FileType = 'compressed' | 'documents' | 'music' | 'video' | 'programs' | 'other'

const extensions: Record<Exclude<FileType, 'other'>, string> = {
  compressed: 'zip rar 7z tar gz tgz bz2 xz zst cab lzh arj',
  documents: 'pdf doc docx xls xlsx ppt pptx odt ods odp txt rtf md csv epub mobi azw3 djvu',
  music: 'mp3 flac wav aac m4a ogg opus wma aiff ape',
  video: 'mp4 mkv webm avi mov wmv flv m4v mpg mpeg ts 3gp',
  programs: 'exe msi msix appx apk iso img dmg deb rpm jar bat ps1',
}

export const fileTypes = [...Object.keys(extensions), 'other'] as FileType[]

const byExtension = new Map(
  Object.entries(extensions).flatMap(([type, list]) =>
    list.split(' ').map((extension) => [extension, type as FileType] as const),
  ),
)

export function fileType(name: string): FileType {
  const extension = name.slice(name.lastIndexOf('.') + 1).toLowerCase()
  return byExtension.get(extension) ?? 'other'
}

export function host(url: string): string {
  try {
    return new URL(url).host
  } catch {
    return url
  }
}
