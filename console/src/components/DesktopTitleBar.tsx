import { ArrowLeft, ArrowRight, PanelLeft, Search } from 'lucide-react'
import type { AppData, ChatScope } from '../types'
import './DesktopTitleBar.css'

interface Props {
  data: AppData
  scope: ChatScope
  sidebarOpen: boolean
  toggleSidebar: () => void
  search: () => void
  back?: () => void
  forward?: () => void
}

export function DesktopTitleBar({
  data,
  scope,
  sidebarOpen,
  toggleSidebar,
  search,
  back,
  forward,
}: Props) {
  const project = data.projects.find((item) => item.id === scope.projectId)
  const parent = scope.agentId ? 'Agents' : project?.name
  const title = scope.id === 'overview' ? 'Rein' : scope.title
  const toggle = sidebarOpen ? '收起侧栏' : '展开侧栏'
  return (
    <header className="desktop-titlebar" data-tauri-drag-region>
      <button aria-label={toggle} title={toggle} onClick={toggleSidebar}>
        <PanelLeft />
      </button>
      <button aria-label="后退" title="后退" disabled={!back} onClick={back}>
        <ArrowLeft />
      </button>
      <button aria-label="前进" title="前进" disabled={!forward} onClick={forward}>
        <ArrowRight />
      </button>
      <button aria-label="搜索项目和需求" title="搜索项目和需求 (⌘K)" onClick={search}>
        <Search />
      </button>
      <div className="desktop-location">
        {parent && (
          <>
            <span>{parent}</span>
            <span className="desktop-slash">/</span>
          </>
        )}
        <span>{title}</span>
      </div>
    </header>
  )
}
