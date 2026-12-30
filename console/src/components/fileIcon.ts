import {
  File,
  FileArchive,
  FileBracesCorner,
  FileChartColumn,
  FileCode,
  FileCog,
  FileHeadphone,
  FileImage,
  FileSpreadsheet,
  FileTerminal,
  FileText,
  FileTypeCorner,
  FileVideoCamera,
  type LucideIcon,
} from 'lucide-react'

const fileIcons = new Map<string, LucideIcon>()
for (const [glyph, extensions] of [
  [
    FileCode,
    'c cc cpp cs css dart go h hpp html java js jsx kt lua php py rb rs scss sql svelte swift ts tsx vue',
  ],
  [FileText, 'doc docx log md mdx odt rst rtf txt'],
  [FileBracesCorner, 'json jsonc xml yaml yml'],
  [FileCog, 'cfg conf env ini lock toml'],
  [FileTerminal, 'bat bash fish ps1 sh zsh'],
  [FileTypeCorner, 'pdf'],
  [FileSpreadsheet, 'csv ods tsv xls xlsx'],
  [FileChartColumn, 'odp ppt pptx'],
  [FileImage, 'avif bmp gif heic ico jpeg jpg png svg tif tiff webp'],
  [FileHeadphone, 'aac flac m4a mp3 ogg wav'],
  [FileVideoCamera, 'avi m4v mkv mov mp4 webm'],
  [FileArchive, '7z bz2 gz rar tar tgz xz zip'],
] as const) {
  for (const extension of extensions.split(' ')) fileIcons.set(extension, glyph)
}

export function fileIcon(path: string) {
  const name = path.split(/[\\/]/).at(-1) ?? ''
  const extension = name.match(/\.([^.]+)$/)?.[1].toLowerCase() ?? ''
  return fileIcons.get(extension) ?? File
}
