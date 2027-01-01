export const desktop = '__REIN_MACOS__' in window
export const primary = desktop || /^Mac/.test(navigator.platform) ? '⌘' : 'Ctrl'

export const defaults = {
  search: 'Mod+K',
  sidebar: 'Mod+\\',
  back: 'Mod+[',
  forward: 'Mod+]',
  settings: 'Mod+,',
  shortcuts: 'Mod+/',
  requirement: 'Mod+Shift+C',
  spec: 'Mod+Shift+S',
  focus: 'Mod+L',
}
export type Command = keyof typeof defaults
export type Bindings = typeof defaults

export const commands: { id: Command; label: string; scope: string; group: string }[] = [
  { id: 'search', label: '快速搜索', scope: '工作台', group: '工作台' },
  { id: 'sidebar', label: '显示或隐藏侧栏', scope: '工作台', group: '工作台' },
  { id: 'back', label: '后退', scope: '工作台', group: '工作台' },
  { id: 'forward', label: '前进', scope: '工作台', group: '工作台' },
  { id: 'settings', label: '打开配置', scope: '桌面端', group: '工作台' },
  { id: 'shortcuts', label: '查看快捷键', scope: '工作台', group: '工作台' },
  { id: 'requirement', label: '新建需求', scope: '已选项目', group: '项目与需求' },
  { id: 'spec', label: '新建 Spec', scope: '已选需求', group: '项目与需求' },
  { id: 'focus', label: '聚焦消息输入框', scope: '当前会话', group: '项目与需求' },
] as const
export const available = commands.filter(({ id }) => desktop || id !== 'settings')

// Use the same representation for recording, comparing and dispatching a chord.
export function chord(e: KeyboardEvent) {
  if (e.isComposing || e.keyCode === 229 || e.getModifierState('AltGraph')) return ''
  const punctuation: Record<string, string> = {
    Slash: '/',
    Backslash: '\\',
    Comma: ',',
    Period: '.',
    Semicolon: ';',
    BracketLeft: '[',
    BracketRight: ']',
    Minus: '-',
    Equal: '=',
  }
  // Letter case (including Caps Lock) is independent of the Shift modifier.
  const key = /^[a-z]$/i.test(e.key)
    ? e.key.toUpperCase()
    : (punctuation[e.code] ?? (/^Key[A-Z]$|^Digit\d$/.test(e.code) ? e.code.at(-1)! : e.key))
  if (!/^[A-Z0-9]$/.test(key) && !Object.values(punctuation).includes(key)) return ''
  if (e.metaKey && e.ctrlKey) return ''
  return [
    e.metaKey || e.ctrlKey ? 'Mod' : '',
    e.altKey ? 'Alt' : '',
    e.shiftKey ? 'Shift' : '',
    key,
  ]
    .filter(Boolean)
    .join('+')
}

export function bindingError(id: Command, value: string, bindings: Bindings) {
  if (!value) return ''
  const other = available.find((c) => c.id !== id && bindings[c.id] === value)
  if (other) return '此组合已用于「' + other.label + '」。请按下其他组合键。'
  if (/^Mod\+[ACVXYZQWRTNHMP]$/.test(value)) return '此组合通常由系统或浏览器使用，请换一个按键。'
  return ''
}

export function focusComposer() {
  const inputs = document.querySelectorAll<HTMLElement>(
    '.composer textarea:not([aria-hidden="true"]), .composer [contenteditable="true"]',
  )
  const visible = Array.from(inputs).filter(
    (el) => el.getClientRects().length && !el.matches(':disabled'),
  )
  const target = visible.find((el) => el.closest('.task-session')) ?? visible[0]
  target?.focus()
}

declare global {
  interface Window {
    __REIN_SYNC_SHORTCUTS__?: (bindings: Bindings) => Promise<void>
  }
  interface WindowEventMap {
    'rein:shortcut': CustomEvent<Command>
  }
}

const browserActions: Record<string, string> = {
  'Mod+K': '搜索或聚焦地址栏',
  'Mod+L': '聚焦地址栏',
  'Mod+Shift+C': '检查网页元素',
  'Mod+Shift+S': '网页截图或另存为',
  'Mod+Shift+I': '打开开发者工具',
  'Mod+Shift+J': '打开控制台或下载列表',
  'Mod+Shift+T': '重新打开关闭的标签页',
  'Mod+Shift+N': '打开无痕窗口',
  'Mod+Shift+W': '关闭窗口',
  'Mod+Shift+B': '切换书签栏',
  'Mod+Shift+D': '为所有标签页添加书签',
  'Mod+Shift+R': '强制刷新页面',
  'Mod+Shift+V': '粘贴纯文本',
  'Mod+Shift+Z': '重做',
  'Mod+D': '添加书签',
  'Mod+F': '查找页面内容',
  'Mod+G': '查找下一处',
  'Mod+J': '查看下载内容',
  'Mod+O': '打开文件',
  'Mod+S': '保存网页',
  'Mod+U': '查看网页源代码',
  'Mod+-': '缩小页面',
  'Mod+=': '放大页面',
  'Mod+0': '重置页面缩放',
  ...(primary === '⌘'
    ? {
        'Mod+[': '返回上一页',
        'Mod+]': '前往下一页',
        'Mod+,': '打开浏览器设置',
        'Mod+Alt+I': '打开开发者工具',
        'Mod+Alt+J': '打开控制台',
        'Mod+Alt+C': '检查网页元素',
      }
    : { 'Mod+H': '查看历史记录' }),
}

export function browserConflict(value: string) {
  if (desktop) return ''
  const action = /^Mod\+[1-9]$/.test(value) ? '切换标签页' : browserActions[value]
  return action ? '浏览器可能优先响应「' + action + '」，如未生效请更换快捷键。' : ''
}
