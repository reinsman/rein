import { useState } from 'react'
import { Popover, Tooltip } from '@mui/material'
import {
  FilePlus2,
  FileText,
  FolderPlus,
  ImagePlus,
  ListPlus,
  Plus,
  type LucideIcon,
} from 'lucide-react'

type PlusActionItem = {
  id: string
  label: string
  description: string
  icon: LucideIcon
}

const plusGroups: { title: string; items: PlusActionItem[] }[] = [
  {
    title: '添加到上下文',
    items: [
      { id: 'file', label: '添加文件', description: '引用工作区文件', icon: FilePlus2 },
      { id: 'directory', label: '添加目录', description: '附加目录上下文', icon: FolderPlus },
      { id: 'image', label: '添加图片', description: '上传或粘贴图片', icon: ImagePlus },
    ],
  },
  {
    title: '快捷创建',
    items: [
      { id: 'spec', label: '创建 Spec', description: '基于当前讨论起草规格', icon: FileText },
      { id: 'task', label: '创建任务', description: '拆分并指派可执行任务', icon: ListPlus },
    ],
  },
]

export function ComposerPlusMenu({
  disabled = false,
  onCreateTask,
}: {
  disabled?: boolean
  onCreateTask?: () => void
}) {
  const [anchor, setAnchor] = useState<HTMLElement | null>(null)
  const open = Boolean(anchor)

  return (
    <>
      <Tooltip title="添加文件、目录或创建内容" enterDelay={350}>
        <button
          type="button"
          className={`composer-plus-btn${open ? ' is-open' : ''}${disabled ? ' is-disabled' : ''}`}
          aria-label="添加或创建"
          aria-haspopup="menu"
          aria-expanded={open}
          disabled={disabled}
          onClick={(event) => setAnchor(open ? null : event.currentTarget)}
        >
          <Plus size={16} strokeWidth={1.9} aria-hidden="true" />
        </button>
      </Tooltip>

      <Popover
        open={open}
        anchorEl={anchor}
        onClose={() => setAnchor(null)}
        anchorOrigin={{ vertical: 'top', horizontal: 'left' }}
        transformOrigin={{ vertical: 'bottom', horizontal: 'left' }}
        slotProps={{
          paper: {
            className: 'composer-cascade-popover',
            elevation: 3,
          },
        }}
      >
        <div className="composer-plus-menu" role="menu" aria-label="添加或创建">
          {plusGroups.map((group, groupIndex) => (
            <div key={group.title} className="composer-plus-group">
              {groupIndex > 0 && <div className="composer-plus-divider" />}
              <div className="composer-cascade-group-label">{group.title}</div>
              {group.items.map((item) => {
                const ItemIcon = item.icon
                return (
                  <button
                    key={item.id}
                    type="button"
                    role="menuitem"
                    className="composer-plus-item"
                    onClick={() => {
                      setAnchor(null)
                      if (item.id === 'task') onCreateTask?.()
                    }}
                  >
                    <span className="composer-plus-item-icon">
                      <ItemIcon size={14} aria-hidden="true" />
                    </span>
                    <span className="composer-plus-item-body">
                      <span className="composer-plus-item-label">{item.label}</span>
                      <span className="composer-plus-item-desc">{item.description}</span>
                    </span>
                    {(item.id !== 'task' || !onCreateTask) && (
                      <span className="composer-plus-soon">即将支持</span>
                    )}
                  </button>
                )
              })}
            </div>
          ))}
        </div>
      </Popover>
    </>
  )
}
