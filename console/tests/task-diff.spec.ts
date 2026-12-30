import { test, expect } from '@playwright/test'
import { taskDiff, type Edit } from '../src/components/taskDiff'

function edit(oldText: string | null, newText: string): Edit {
  return { path: '/repo/a.ts', format: 'acp', kind: 'modify', text: '', oldText, newText }
}
function patch(before: string, after: string): Edit {
  return {
    path: 'a.ts',
    format: 'unified',
    kind: 'modify',
    text: `@@ -4 +4 @@\n-${before}\n+${after}`,
  }
}

test('task changes keep only verified net differences and preserve original events', () => {
  const records = [edit('A', 'B'), edit('B', 'C'), edit('C', 'D')]
  const result = taskDiff(records, '/repo')
  expect(result).toMatchObject([
    { path: 'a.ts', added: 1, deleted: 1, contents: { before: 'A', after: 'D' } },
  ])
  expect(records[0].newText).toBe('B')
  expect(taskDiff([...records, edit('D', 'A')], '/repo')).toEqual([])
  expect(taskDiff([edit('A', 'B'), edit('C', 'A')], '/repo')[0].partial).toBe(true)
  expect(
    taskDiff(
      [edit(null, 'A'), { kind: 'delete', format: 'delete', text: 'A', path: 'a.ts' }],
      '/repo',
    ),
  ).toEqual([])
  expect(taskDiff([edit('A', '')], '/repo')[0].contents?.after).toBe('')
})
test('patch chains must agree on line positions and contents', () => {
  expect(taskDiff([patch('a', 'b'), patch('b', 'a')], '/repo')).toEqual([])
  const [result] = taskDiff([patch('a', 'b'), patch('b', 'c')], '/repo')
  expect(result.patch).toContain('@@ -4,1 +4,1 @@\n-a\n+c')
  expect(taskDiff([patch('a', 'b'), patch('c', 'a')], '/repo')[0].partial).toBe(true)
  expect(
    taskDiff([patch('a', 'b'), edit('1\n2\n3\nb\n', '1\n2\n3\nc\n')], '/repo')[0].contents?.before,
  ).toBe('1\n2\n3\na\n')
  expect(taskDiff([{ ...patch('x', 'y'), format: 'write' }], '/repo')[0].partial).toBe(true)
})
test('rename follows the original file and distinct working directories stay separate', () => {
  const rename = { ...edit('A', 'B'), destination: '/repo/b.ts' }
  expect(taskDiff([rename, { ...edit('B', 'C'), path: 'b.ts' }], '/repo')).toMatchObject([
    { path: 'b.ts', contents: { before: 'A', after: 'C' } },
  ])
  expect(
    taskDiff(
      ['/repo', '/other'].map((directory) => ({ ...edit('A', 'B'), directory, path: 'a.ts' })),
      '/repo',
    ),
  ).toHaveLength(2)
})
