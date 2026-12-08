import { fromMarkdown } from 'mdast-util-from-markdown'
import { toString } from 'mdast-util-to-string'

type Block = ReturnType<typeof fromMarkdown>['children'][number]

function plain(block: Block) {
  if (block.type === 'html') return ''
  return toString(block, { includeHtml: false }).replace(/\s+/g, ' ').trim()
}

function structuralHeading(block: Block) {
  return block.type === 'heading' ? block.depth : Infinity
}

export function memoryFragments(markdown: string | null | undefined) {
  if (!markdown?.trim()) return []
  const blocks = fromMarkdown(markdown).children
  const first = blocks[0]
  const remainder = blocks.slice(1)
  // A lone leading H1 names the document when it has its own sections or list entries.
  const hasDocumentTitle =
    first?.type === 'heading' &&
    first.depth === 1 &&
    !remainder.some((block) => structuralHeading(block) === 1) &&
    remainder.some((block) => block.type === 'heading' || block.type === 'list')
  const structure = hasDocumentTitle ? remainder : blocks
  const outerLevel = structure.reduce(
    (level, block) => Math.min(level, structuralHeading(block)),
    Infinity,
  )
  if (Number.isFinite(outerLevel)) {
    const headings = structure.flatMap((block, index) =>
      structuralHeading(block) === outerLevel ? [{ title: plain(block), index }] : [],
    )
    return headings.flatMap(({ title, index }, i) => {
      if (!title) return []
      const section = structure.slice(index + 1, headings[i + 1]?.index)
      const summary = section
        .filter((block) => block.type !== 'heading')
        .map(plain)
        .find(Boolean)
      return [{ title, summary: summary || title }]
    })
  }

  const list = structure.flatMap((block) =>
    block.type === 'list'
      ? block.children.flatMap(({ children }) => {
          const [firstBlock, ...detail] = children
          const title = firstBlock && plain(firstBlock).replace(/^\[[ xX]\]\s+/, '')
          return title ? [{ title, summary: detail.map(plain).find(Boolean) || title }] : []
        })
      : [],
  )
  if (list.length) return list

  for (const block of blocks) {
    if (!plain(block)) continue
    const title = toString(block, { includeHtml: false })
      .split(/\r?\n/)
      .map((line) => line.trim())
      .find(Boolean)
    if (title) return [{ title, summary: title }]
  }
  return []
}
