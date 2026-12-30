import { applyPatch, parsePatch, reversePatch, structuredPatch, formatPatch } from 'diff'
import type { FileChange } from '../services/localService'

export type Edit = Omit<FileChange, 'lines'> & {
  directory?: string | null
  oldText?: string | null
  newText?: string
}

type Pair = { before: string | null; after: string | null }
function pair(edit: Edit): Pair | undefined {
  if (edit.newText !== undefined && edit.oldText !== undefined)
    return { before: edit.oldText, after: edit.newText }
  if (edit.kind === 'add') return { before: null, after: edit.text }
  if (edit.kind === 'delete') return { before: edit.text, after: null }
}

function patch(edit: Edit) {
  const patches = parsePatch(edit.text)
  if (patches.length !== 1 || !patches[0].hunks.length) throw Error('Missing patch')
  return patches[0]
}

// Verify against the exact recorded coordinates. A fuzzy match elsewhere in the file
// could silently turn a discontinuity into a misleading final change.
function apply(source: string | null, edit: Edit, reverse = false) {
  if (source == null || edit.format !== 'unified') throw Error('Missing baseline')
  const delta = reverse ? reversePatch(patch(edit)) : patch(edit)
  const lines = source.split('\n')
  for (const hunk of delta.hunks) {
    let index = hunk.oldStart - 1
    for (const line of hunk.lines) {
      if (!/^[ -]/.test(line)) continue
      if (lines[index++]?.replace(/\r$/, '') !== line.slice(1).replace(/\r$/, ''))
        throw Error('Inconsistent patch')
    }
  }
  const result = applyPatch(source, delta)
  if (result === false) throw Error('Inconsistent patch')
  return result
}

function combine(edits: Edit[]): Pair | undefined {
  const anchor = edits.findIndex((edit) => !!pair(edit))
  if (anchor < 0) return
  let { before, after } = pair(edits[anchor])!
  for (let i = anchor - 1; i >= 0; i--) before = apply(before, edits[i], true)
  for (const edit of edits.slice(anchor + 1)) {
    const next = pair(edit)
    if (!next) after = apply(after, edit)
    else {
      if (after !== next.before) throw Error('Missing intermediate content')
      after = next.after
    }
  }
  return { before, after }
}

// Without a complete file, coalesce only patches whose entire recorded ranges match.
function combineHunks(edits: Edit[], path: string) {
  if (edits.some((e) => e.format !== 'unified')) return
  const first = patch(edits[0])
  if (edits.length === 1) return first
  let previous = first
  const side = (lines: string[], omit: string) =>
    lines.filter((l) => !l.startsWith(omit)).map((l) => l.slice(1))
  for (const edit of edits.slice(1)) {
    const next = patch(edit)
    if (next.hunks.length !== previous.hunks.length) return
    for (const [i, h] of next.hunks.entries()) {
      const prev = previous.hunks[i]
      if (
        prev.newStart !== h.oldStart ||
        prev.newLines !== h.oldLines ||
        [...h.lines, ...prev.lines].some((l) => l.startsWith('\\')) ||
        JSON.stringify(side(prev.lines, '-')) !== JSON.stringify(side(h.lines, '+'))
      )
        return
    }
    previous = next
  }
  const hunks = first.hunks.flatMap((h, i) => {
    const last = previous.hunks[i]
    const text = (lines: string[]) => lines.map((l) => l + '\n').join('')
    const diff = structuredPatch(
      path,
      path,
      text(side(h.lines, '+')),
      text(side(last.lines, '-')),
      '',
      '',
      { timeout: 150 },
    )
    if (!diff) throw Error('Large patch')
    return diff.hunks.map((part) => ({
      ...part,
      oldStart: part.oldStart + h.oldStart - 1,
      newStart: part.newStart + last.newStart - 1,
    }))
  })
  return { ...first, hunks }
}

export function summarize(path: string, edits: Edit[]) {
  const base = {
    path,
    edits,
    added: 0,
    deleted: 0,
    partial: true,
    contents: undefined as Pair | undefined,
    patch: '',
  }
  try {
    const contents = combine(edits)
    const diff = contents
      ? structuredPatch(path, path, contents.before ?? '', contents.after ?? '', '', '', {
          timeout: 200,
        })
      : combineHunks(edits, path)
    if (!diff) return base
    if (
      !diff.hunks.length &&
      !edits.some((e) => e.destination) &&
      (!contents || contents.before === contents.after)
    )
      return
    for (const h of diff.hunks)
      for (const line of h.lines) {
        if (line.startsWith('+')) base.added++
        if (line.startsWith('-')) base.deleted++
      }
    return {
      ...base,
      partial: false,
      contents,
      patch: contents
        ? ''
        : formatPatch({ ...diff, oldFileName: 'a/' + path, newFileName: 'b/' + path }),
    }
  } catch {
    return base
  }
}

export function taskDiff(edits: Edit[], directory: string) {
  const files = new Map<string, Edit[]>()
  for (const edit of edits) {
    const root = (edit.directory || directory || '').replace(/\/+$/, '')
    const resolve = (path: string) =>
      path.startsWith('/') ? path : root + '/' + path.replace(/^\.\//, '')
    const source = resolve(edit.path)
    const target = edit.destination ? resolve(edit.destination) : source
    const chain = files.get(source) ?? []
    if (source !== target) files.delete(source)
    files.set(target, [...(target !== source ? (files.get(target) ?? []) : []), ...chain, edit])
  }
  const roots = new Set(edits.map((e) => e.directory || directory))
  const prefix =
    (roots.size === 1 ? edits[0]?.directory || directory : directory)?.replace(/\/+$/, '') + '/'
  return Array.from(files, ([path, edits]) =>
    summarize(path.startsWith(prefix) ? path.slice(prefix.length) : path, edits),
  )
    .filter((file) => !!file)
    .sort((a, b) => a.path.localeCompare(b.path))
}
export type TaskDiffFile = ReturnType<typeof taskDiff>[number]
