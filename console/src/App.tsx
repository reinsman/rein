import { useAppearance, builtins, type Appearance } from './appearance'
import { request } from './services/localService'
import { QuickSearch } from './components/QuickSearch'
import { ReinLogo } from './components/ReinLogo'
import { useCallback, useEffect, useRef, useState } from 'react'
import type { CSSProperties } from 'react'
import { ChevronRight, CircleUserRound, LifeBuoy, Settings as SettingsIcon } from 'lucide-react'
import {
  ThemeProvider,
  CssBaseline,
  Alert,
  Button,
  CircularProgress,
  Dialog,
  DialogContent,
  DialogTitle,
  Drawer,
  MenuItem,
  MenuList,
  Select,
  Popover,
  Snackbar,
  TextField,
  useMediaQuery,
} from '@mui/material'
import type { Agent, AppData, ChatScope, Project, Requirement, TaskStatus } from './types'
import { defaultScope, reinService } from './services/reinService'
import { preferencesService } from './services/preferences'
import { Sidebar, SidebarRail } from './components/Sidebar'
import { EntityDialog } from './components/EntityDialog'
import type { EntityEditor } from './components/EntityDialog'
import { MemoryPanel } from './components/MemoryPanel'
import { NodeStatusProvider } from './components/NodeStatus'
import { Chat } from './components/Chat'
import { TaskPanel } from './components/TaskPanel'
import { SpecPanel } from './components/SpecPanel'
import { AgentChat } from './components/AgentChat'
import { TaskDetails } from './components/TaskDetails'
import { Settings } from './components/Settings'
import { AgentSettings } from './components/AgentSettings'
import { Action, AgentAvatar, Icon } from './components/shared'
import { minimumPaneWidth, statusLabels } from './constants'
import type { QueueRole } from './services/workflow'
import { statusColors } from './theme'
import './App.css'
import { DesktopTitleBar } from './components/DesktopTitleBar'

import { desktop, focusComposer, primary } from './shortcuts'
import { WorkspaceShortcuts } from './components/WorkspaceShortcuts'

export default function App() {
  const [initialNavigation] = useState(preferencesService.navigation)
  const [navigationReady, setNavigationReady] = useState(!initialNavigation)
  const pendingNavigation = useRef(initialNavigation)
  const projectsReady = useRef(false)
  const [data, setData] = useState<AppData | null>(null)
  const [scope, setScope] = useState<ChatScope>(initialNavigation?.scope ?? defaultScope)
  const [currentProjectId, setCurrentProjectId] = useState(
    initialNavigation?.currentProjectId ?? defaultScope.projectId!,
  )
  const [currentRequirementId, setCurrentRequirementId] = useState<string | undefined>(
    initialNavigation?.currentRequirementId ?? defaultScope.requirementId,
  )
  const [entityEditor, setEntityEditor] = useState<EntityEditor | null>(null)
  const [trail, setTrail] = useState<{ past: ChatScope[]; future: ChatScope[] }>({ past: [], future: [] })
  const [sidebarVisible, setSidebarVisible] = useState(preferencesService.sidebar)
  const [searchOpen, setSearchOpen] = useState(false)
  const [recent, setRecent] = useState<string[]>(() => [scope.id])
  const [mobileNav, setMobileNav] = useState(false)
  const [mobilePanel, setMobilePanel] = useState<'chat' | 'tasks'>(
    initialNavigation?.mobilePanel ?? 'chat',
  )
  const [split, setSplit] = useState(preferencesService.split)
  const [forkOpen, setForkOpen] = useState(false)
  const [historyRevision, setHistoryRevision] = useState(0)
  const refreshHistoryIndex = useCallback(() => setHistoryRevision((value) => value + 1), [])
  const [dragging, setDragging] = useState(false)
  const [selectedTask, setSelectedTask] = useState<string | null>(null)
  const [expanded, setExpanded] = useState(false)
  const [detailDefaultWidth, setDetailDefaultWidth] = useState(640)
  const [detailWidthRatio, setDetailWidthRatio] = useState(preferencesService.detailRatio)
  const [accountAnchor, setAccountAnchor] = useState<HTMLElement | null>(null)
  const [settings, setSettings] = useState<boolean | 'shortcuts' | 'general'>(false)
  const [bindings, setBindings] = useState(preferencesService.shortcuts)
  const [bindingsSaved, setBindingsSaved] = useState(true)
  const [configuredAgent, setConfiguredAgent] = useState<Agent | 'new' | null>(null)
  const [preferences, setPreferences] = useState(preferencesService.load)
  const [notice, setNotice] = useState('')
  const [themes, setThemes] = useState<Record<string, Appearance>>({})
  const [preview, setPreview] = useState<Appearance | null>(null)
  useEffect(() => {
    const controller = new AbortController()
    request<Record<string, Appearance>>('/api/themes', { signal: controller.signal })
      .then(setThemes)
      .catch(() => {
        if (!controller.signal.aborted) setNotice('无法加载自定义主题')
      })
    return () => controller.abort()
  }, [settings])
  const activeTheme = Object.hasOwn(builtins, preferences.theme)
    ? builtins[preferences.theme]
    : Object.hasOwn(themes, preferences.theme)
      ? themes[preferences.theme]
      : builtins.rein
  const { mode, mui, palette } = useAppearance(preferences.appearance, preview ?? activeTheme)
  function savePreferences(next: typeof preferences) {
    setPreferences(next)
    return preferencesService.save(next)
  }
  const [info, setInfo] = useState<'help' | 'profile' | 'members' | null>(null)
  const [userName, setUserName] = useState(preferencesService.userName)
  const [nameDraft, setNameDraft] = useState(preferencesService.userName)
  const [createStatus, setCreateStatus] = useState<TaskStatus | null>(null)
  const [taskTitle, setTaskTitle] = useState('')
  const [taskRole, setTaskRole] = useState<QueueRole>('coding')
  const splitRef = useRef<HTMLDivElement>(null)
  const taskOpenerRef = useRef<HTMLElement | null>(null)
  const dirtySpec = useRef<string | undefined>(undefined)
  const [specRunning, setSpecRunning] = useState(false)
  const [lastTaskId, setLastTaskId] = useState('T-24')
  const compact = useMediaQuery('(max-width: 1199px)')
  const mobile = useMediaQuery('(max-width: 899px)')
  const [viewportWidth, setViewportWidth] = useState(() => window.innerWidth)
  // Normalize against the expanded sidebar so collapsing it gives all released space to Todo.
  const referenceWidth = Math.max(1, viewportWidth - 296 - 1)
  const workspaceWidth = viewportWidth - (!compact && sidebarVisible ? 296 : 48) - 1
  const canSplitChat = !mobile && workspaceWidth >= 3 * minimumPaneWidth + 1
  const forkWidth = forkOpen && canSplitChat ? minimumPaneWidth + 1 : 0
  const minChatWidth = minimumPaneWidth + forkWidth
  const maxChatWidth = workspaceWidth - minimumPaneWidth
  const chatWidth = Math.max(
    minChatWidth,
    Math.min(maxChatWidth, split * referenceWidth + forkWidth),
  )
  const splitValueRef = useRef(split)
  useEffect(() => {
    const resize = () => setViewportWidth(window.innerWidth)
    window.addEventListener('resize', resize)
    return () => window.removeEventListener('resize', resize)
  }, [])
  useEffect(() => {
    let disposed = false
    function receive(value: AppData) {
      if (disposed) return
      setData(value)
      const pending = pendingNavigation.current
      if (!pending || !projectsReady.current || value.projectError) return
      const saved = pending.scope
      if (saved.agentId && (value.agentLoading || value.agentError)) return
      if ((saved.specId || pending.selectedTask) && (!value.workflow || value.workflowError)) return
      const spec = value.workflow?.specs.find((item) => item.id === saved.specId)
      const agent = value.agents.find((item) => item.id === saved.agentId)
      const requirement = value.requirements.find(
        (item) => item.id === (spec?.requirement_id ?? saved.requirementId),
      )
      const project = value.projects.find(
        (item) =>
          item.id === (requirement?.projectId ?? saved.projectId ?? pending.currentProjectId),
      )
      const next: ChatScope =
        spec && requirement
          ? {
              id: spec.id,
              title: `${requirement.title} - ${spec.title}`,
              label: 'Spec',
              specId: spec.id,
              projectId: spec.project_id,
              requirementId: requirement.id,
            }
          : agent
            ? { id: `agent-${agent.id}`, title: agent.name, label: 'Agent 对话', agentId: agent.id }
            : requirement
              ? {
                  id: requirement.id,
                  title: requirement.title,
                  label: '当前需求',
                  projectId: requirement.projectId,
                  requirementId: requirement.id,
                }
              : {
                  ...defaultScope,
                  ...(project ? { projectId: project.id, label: '当前项目' } : {}),
                }
      setScope(next)
      setCurrentProjectId(project?.id ?? '')
      setCurrentRequirementId(
        requirement?.id ??
          value.requirements.find(
            (item) => item.id === pending.currentRequirementId && item.projectId === project?.id,
          )?.id,
      )
      const task = value.tasks.find((item) => item.id === pending.selectedTask)
      setSelectedTask(task?.id ?? null)
      if (task) {
        setLastTaskId(task.id)
        setExpanded(pending.expanded)
      }
      setNavigationReady(true)
      pendingNavigation.current = null
    }
    void reinService.getData(initialNavigation?.scope ?? defaultScope).then((value) => {
      projectsReady.current = true
      receive(value)
    })
    const unsubscribe = reinService.subscribe(receive)
    return () => {
      disposed = true
      unsubscribe()
    }
  }, [initialNavigation])
  useEffect(() => {
    if (navigationReady) void reinService.openScope(scope)
  }, [navigationReady, scope])
  useEffect(() => {
    if (navigationReady)
      preferencesService.setNavigation({
        scope,
        currentProjectId,
        currentRequirementId,
        selectedTask,
        expanded,
        mobilePanel,
      })
  }, [
    navigationReady,
    scope,
    currentProjectId,
    currentRequirementId,
    selectedTask,
    expanded,
    mobilePanel,
  ])
  const openSearch = () => setSearchOpen(true)
  function toggleSidebar() {
    if (compact) setMobileNav((v) => !v)
    else {
      setSidebarVisible((v) => !v)
      preferencesService.setSidebar(!sidebarVisible)
    }
  }
  function changeScope(next: ChatScope, direction?: "back" | "forward") {
    if (dirtySpec.current && !window.confirm('Spec 文档尚未保存，放弃更改并切换？')) return
    if (next.id !== scope.id || next.sessionId !== scope.sessionId) {
      if (direction === 'back') {
        setTrail({ past: trail.past.slice(0, -1), future: [scope, ...trail.future] })
      } else if (direction === 'forward') {
        setTrail({ past: [...trail.past, scope], future: trail.future.slice(1) })
      } else {
        setTrail({ past: [...trail.past.slice(-49), scope], future: [] })
      }
    }
    dirtySpec.current = undefined
    pendingNavigation.current = null
    setNavigationReady(true)
    if (next.projectId) {
      setCurrentProjectId(next.projectId)
      setCurrentRequirementId(
        next.requirementId ??
          (next.projectId === currentProjectId
            ? currentRequirementId
            : data?.requirements.find((r) => r.projectId === next.projectId)?.id),
      )
    }
    setMobilePanel('chat')
    if (next.id !== 'overview') {
      setRecent((ids) => [next.id, ...ids.filter((id) => id !== next.id)].slice(0, 12))
    }
    setScope(next)
    setSelectedTask(null)
    setMobileNav(false)
  }
  function showTask(id: string) {
    pendingNavigation.current = null
    setNavigationReady(true)
    taskOpenerRef.current = document.activeElement as HTMLElement
    const titleRight = splitRef.current
      ?.querySelector('.task-panel h2, .memory-panel h2')
      ?.getBoundingClientRect().right
    setDetailDefaultWidth(
      !mobile && titleRight ? window.innerWidth - titleRight : window.innerWidth,
    )
    setLastTaskId(id)
    setSelectedTask(id)
    setExpanded(false)
  }
  function closeTask() {
    setSelectedTask(null)
    requestAnimationFrame(() => taskOpenerRef.current?.focus())
  }
  function adjustSplit(clientX: number) {
    const layout = splitRef.current
    if (!layout) return
    const rect = layout.getBoundingClientRect()
    const width = Math.max(minChatWidth, Math.min(maxChatWidth, clientX - rect.left))
    if (width === chatWidth) return
    const next = (width - forkWidth) / referenceWidth
    setSplit(next)
    splitValueRef.current = next
  }
  const notify = (text: string) => setNotice(text)
  const snackbar = (
    <Snackbar
      open={!!notice}
      autoHideDuration={3500}
      onClose={(_, reason) => {
        if (reason !== 'clickaway') setNotice('')
      }}
      anchorOrigin={{ vertical: 'bottom', horizontal: 'center' }}
    >
      <Alert severity="info" onClose={() => setNotice('')} sx={{ fontSize: 12 }}>
        {notice}
      </Alert>
    </Snackbar>
  )
  if (!data || (!navigationReady && !data.projectError && !data.workflowError && !data.agentError))
    return (
      <div className="app-loading">
        <CircularProgress size={22} />
        <span>正在载入 Rein…</span>
      </div>
    )
  const sidebarProps = {
    data,
    scope,
    currentProjectId,
    currentRequirementId,
    onScope: changeScope,
    onTask: showTask,
    onHide: toggleSidebar,
    onSearch: openSearch,
    onAccount: setAccountAnchor,
    mode,
    decoration: palette.decoration,
    onToggleMode: () => {
      if (!savePreferences({ ...preferences, appearance: mode === 'dark' ? '浅色' : '深色' }))
        notify('外观仅在本次会话有效')
    },
    userName,
    onProject: (project?: Project) => setEntityEditor({ kind: 'project', project }),
    onRequirement: (projectId: string, requirement?: Requirement) =>
      setEntityEditor({ kind: 'requirement', projectId, requirement }),
    onSpec: (requirement: Requirement) =>
      setEntityEditor({ kind: 'spec', projectId: requirement.projectId, requirement }),
    onEditSpec: (requirement: Requirement, spec: NonNullable<EntityEditor['spec']>) =>
      setEntityEditor({ kind: 'spec', projectId: requirement.projectId, requirement, spec }),
    onDeleteSpec: async (requirement: Requirement, spec: NonNullable<EntityEditor['spec']>) => {
      if (!window.confirm(`确定删除 Spec「${spec.title}」及其关联任务和文档吗？`)) return
      try {
        await reinService.deleteSpec(spec.id)
        if (dirtySpec.current === spec.id) dirtySpec.current = undefined
        if (scope.specId === spec.id) {
          changeScope({
            id: requirement.id,
            title: requirement.title,
            label: '当前需求',
            projectId: requirement.projectId,
            requirementId: requirement.id,
          })
        }
        notify('Spec 已删除')
      } catch (failure) {
        notify(failure instanceof Error ? failure.message : '删除 Spec 失败')
      }
    },
    onAgentSettings: (agent: Agent) => setConfiguredAgent(agent),
    onCreateAgent: () => setConfiguredAgent('new'),
    notify,
  }
  const activeRequirement = data.requirements.find((item) => item.id === scope.requirementId)
  const selectedAgent = data.agents.find((agent) => agent.id === scope.agentId)
  const selectedSpec = data.workflow?.specs.find((spec) => spec.id === scope.specId)
  const mainAgent = data.agents.find((agent) => agent.id === data.workflow?.settings.main_agent)
  const sidebar = <Sidebar {...sidebarProps} />
  const back = trail.past.length ? () => changeScope(trail.past.at(-1)!, 'back') : undefined
  const forward = trail.future.length ? () => changeScope(trail.future[0], 'forward') : undefined
  const workspace = (
    <div
      className={`app-shell ${desktop ? "desktop-mac" : ""} ${dragging ? 'is-resizing' : ''} ${preferences.fontSize.startsWith('14') ? 'font-standard' : ''}`}
      style={
        {
          '--task-todo': statusColors.todo,
          '--task-running': statusColors.running,
          '--task-done': statusColors.done,
          '--waiting-bg': statusColors.waitingBackground,
          '--waiting-border': statusColors.waitingBorder,
          '--waiting-text': statusColors.waitingText,
          '--waiting-badge': statusColors.waitingBadge,
        } as CSSProperties
      }
    >
      {desktop && (
        <DesktopTitleBar
          data={data}
          scope={scope}
          sidebarOpen={compact ? mobileNav : sidebarVisible}
          toggleSidebar={toggleSidebar}
          search={openSearch}
          back={back}
          forward={forward}
        />
      )}
      {!compact && sidebarVisible ? sidebar : <SidebarRail {...sidebarProps} />}
      <Drawer
        open={compact && mobileNav}
        onClose={() => setMobileNav(false)}
        slotProps={{ paper: { sx: { width: 296, maxWidth: 'calc(100vw - 40px)' } } }}
      >
        {sidebar}
      </Drawer>
      <main className="main-workspace">
        {mobile && (
          <div className="compact-toolbar">
            <ReinLogo />
            <span>Rein</span>
            <span className="spacer" />
            {mobile && (
              <div className="mobile-view-switch">
                <Button
                  variant={mobilePanel === 'chat' ? 'contained' : 'text'}
                  onClick={() => setMobilePanel('chat')}
                >
                  {selectedAgent ? '私聊' : selectedSpec ? '主 Agent' : '群聊'}
                </Button>
                <Button
                  variant={mobilePanel === 'tasks' ? 'contained' : 'text'}
                  onClick={() => setMobilePanel('tasks')}
                >
                  {selectedAgent ? 'Memory' : selectedSpec ? 'Spec' : '任务'}
                </Button>
              </div>
            )}
          </div>
        )}
        <div
          className={`split-layout ${mobile ? `mobile-show-${mobilePanel}` : ''}`}
          ref={splitRef}
          style={{
            gridTemplateColumns: mobile
              ? undefined
              : `${chatWidth}px 1px minmax(${minimumPaneWidth}px, 1fr)`,
          }}
        >
          {selectedSpec ? (
            mainAgent ? (
              <AgentChat
                key={`${selectedSpec.id}-${mainAgent.id}`}
                spec={selectedSpec}
                hasUnsavedSpec={() => dirtySpec.current === selectedSpec.id}
                onActiveChange={setSpecRunning}
                members={data.agents}
                title={scope.title}
                agent={mainAgent}
                userName={userName}
                sendMode={preferences.sendMode}
                canSplitChat={canSplitChat}
                onSessionsDeleted={refreshHistoryIndex}
                onForkVisibilityChange={setForkOpen}
              />
            ) : (
              <section className="chat-panel">
                <header className="panel-header">
                  <Icon name="spec" />
                  <h1>{scope.title}</h1>
                </header>
                <div className="empty-message">
                  <Icon name="agents" />
                  <p>请先设置主 Agent</p>
                  <Button onClick={() => setSettings(true)}>打开系统配置</Button>
                </div>
              </section>
            )
          ) : (
            <Chat
              data={data}
              scope={scope}
              onTask={showTask}
              notify={notify}
              sendMode={preferences.sendMode}
              canSplitChat={canSplitChat}
              onForkVisibilityChange={setForkOpen}
              onSessionsDeleted={refreshHistoryIndex}
              userName={userName}
              onSettings={() => setSettings(true)}
            />
          )}
          <div
            className="split-divider"
            role="separator"
            aria-label="调整聊天与任务栏宽度"
            aria-orientation="vertical"
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={Math.min(100, Math.round((chatWidth / workspaceWidth) * 100))}
            tabIndex={0}
            onKeyDown={(e) => {
              if (e.key === 'ArrowLeft' || e.key === 'ArrowRight') {
                e.preventDefault()
                const rect = splitRef.current!.getBoundingClientRect()
                adjustSplit(rect.left + chatWidth + (e.key === 'ArrowRight' ? 24 : -24))
                preferencesService.setSplit(splitValueRef.current)
              }
            }}
            onPointerDown={(e) => {
              e.preventDefault()
              e.currentTarget.setPointerCapture(e.pointerId)
              setDragging(true)
            }}
            onPointerMove={(e) => {
              if (e.currentTarget.hasPointerCapture(e.pointerId)) adjustSplit(e.clientX)
            }}
            onPointerUp={(e) => {
              e.currentTarget.releasePointerCapture(e.pointerId)
              setDragging(false)
              preferencesService.setSplit(splitValueRef.current)
            }}
            onPointerCancel={() => setDragging(false)}
            onLostPointerCapture={() => setDragging(false)}
          >
            <span className="split-handle">
              <Icon name="drag" size={14} />
            </span>
          </div>
          {selectedAgent ? (
            <MemoryPanel
              key={JSON.stringify([
                selectedAgent.id,
                selectedAgent.memory?.provider === 'openviking'
                  ? selectedAgent.memory.base_path
                  : null,
              ])}
              agent={selectedAgent}
              data={data}
              historyRevision={historyRevision}
              onTask={showTask}
            />
          ) : selectedSpec ? (
            <SpecPanel
              key={selectedSpec.id}
              spec={selectedSpec}
              agentRunning={specRunning}
              data={data}
              onTask={showTask}
              onSettings={() => setSettings(true)}
              notify={notify}
              onDirtyChange={(dirty) => {
                if (dirty) dirtySpec.current = selectedSpec.id
                else if (dirtySpec.current === selectedSpec.id) dirtySpec.current = undefined
              }}
            />
          ) : (
            <TaskPanel
              data={data}
              scope={scope}
              selectedId={selectedTask ?? lastTaskId}
              onTask={showTask}
              onCreate={() => {
                setCreateStatus('todo')
                setTaskTitle('')
                setTaskRole('coding')
              }}
              notify={notify}
              onSettings={() => setSettings(true)}
              onSpec={(id) => {
                const spec = data.workflow?.specs.find((spec) => spec.id === id)
                const requirement = data.requirements.find(
                  (requirement) => requirement.id === spec?.requirement_id,
                )
                if (spec && requirement)
                  changeScope({
                    id: spec.id,
                    title: `${requirement.title} - ${spec.title}`,
                    label: 'Spec',
                    projectId: spec.project_id,
                    requirementId: spec.requirement_id,
                    specId: spec.id,
                  })
              }}
            />
          )}
        </div>
      </main>
      <TaskDetails
        onTask={setSelectedTask}
        key={selectedTask ?? 'closed'}
        data={data}
        task={data.tasks.find((t) => t.id === selectedTask)}
        expanded={expanded}
        defaultWidth={detailDefaultWidth}
        todoWidth={mobile ? viewportWidth : Math.max(minimumPaneWidth, workspaceWidth - chatWidth)}
        panelLabel={selectedAgent ? 'Memory' : selectedSpec ? 'Spec' : 'Todo'}
        chatLabel={selectedAgent ? '私聊' : selectedSpec ? '对话' : '群聊'}
        widthRatio={detailWidthRatio}
        onWidthRatioChange={(ratio) => {
          setDetailWidthRatio(ratio)
          preferencesService.setDetailRatio(ratio)
        }}
        availableLeft={!compact && sidebarVisible ? 296 : 48}
        onExpand={() => setExpanded((v) => !v)}
        onClose={closeTask}
        notify={notify}
      />
      <Popover
        anchorEl={accountAnchor}
        open={!!accountAnchor}
        onClose={() => setAccountAnchor(null)}
        anchorOrigin={
          accountAnchor?.classList.contains('rail-account')
            ? { vertical: 'bottom', horizontal: 'right' }
            : { vertical: 'top', horizontal: 'left' }
        }
        transformOrigin={
          accountAnchor?.classList.contains('rail-account')
            ? { vertical: 'bottom', horizontal: 'left' }
            : { vertical: 'bottom', horizontal: 'left' }
        }
        slotProps={{
          paper: {
            className: 'account-menu',
            sx: accountAnchor?.classList.contains('rail-account')
              ? { marginLeft: '10px', width: 248 }
              : {
                  marginTop: '-8px',
                  width: accountAnchor ? `${accountAnchor.offsetWidth}px` : 264,
                },
          },
        }}
      >
        <button
          type="button"
          className="account-menu-header"
          onClick={() => {
            setAccountAnchor(null)
            setNameDraft(userName)
            setInfo('profile')
          }}
        >
          <AgentAvatar size={28} />
          <div className="account-menu-identity">
            <strong title={userName}>{userName}</strong>
            <span>本机用户</span>
          </div>
          <ChevronRight
            className="account-menu-chevron"
            size={15}
            strokeWidth={1.75}
            aria-hidden="true"
          />
        </button>
        <div className="account-menu-divider" aria-hidden="true" />
        <MenuList
          className="account-menu-list"
          aria-label="个人菜单"
          onKeyDown={(e) => {
            if (e.key === 'Escape') setAccountAnchor(null)
          }}
        >
          <MenuItem
            className="account-menu-item"
            onClick={() => {
              setAccountAnchor(null)
              setNameDraft(userName)
              setInfo('profile')
            }}
          >
            <CircleUserRound
              className="account-menu-icon"
              size={17}
              strokeWidth={1.75}
              aria-hidden="true"
            />
            <span>个人资料</span>
          </MenuItem>
          <MenuItem
            className="account-menu-item"
            onClick={() => {
              setAccountAnchor(null)
              setSettings(true)
            }}
          >
            <SettingsIcon
              className="account-menu-icon"
              size={17}
              strokeWidth={1.75}
              aria-hidden="true"
            />
            <span>设置</span>
            {desktop && bindings.settings && (
              <span className="account-menu-keys" aria-hidden="true">
                {bindings.settings.split('+').map((k) => (
                  <span key={k} className="account-menu-key">
                    {k === 'Mod' ? primary : k === 'Shift' ? '⇧' : k === 'Alt' && primary === '⌘' ? '⌥' : k}
                  </span>
                ))}
              </span>
            )}
          </MenuItem>
          <li className="account-menu-divider account-menu-divider-inner" role="separator" />
          <MenuItem
            className="account-menu-item"
            onClick={() => {
              setAccountAnchor(null)
              setInfo('help')
            }}
          >
            <LifeBuoy
              className="account-menu-icon"
              size={17}
              strokeWidth={1.75}
              aria-hidden="true"
            />
            <span>帮助</span>
            <ChevronRight
              className="account-menu-chevron"
              size={15}
              strokeWidth={1.75}
              aria-hidden="true"
            />
          </MenuItem>
        </MenuList>
      </Popover>
      <WorkspaceShortcuts
        bindings={bindings}
        searchOpen={searchOpen}
        actions={{
          search: () => setSearchOpen((open) => !open),
          sidebar: toggleSidebar,
          back,
          forward,
          settings: () => setSettings('general'),
          shortcuts: () => setSettings('shortcuts'),
          requirement: scope.projectId && data.projects.some((item) => item.id === scope.projectId)
            ? () => sidebarProps.onRequirement(scope.projectId!)
            : undefined,
          spec: activeRequirement ? () => sidebarProps.onSpec(activeRequirement) : undefined,
          focus: focusComposer,
        }}
      />
      <Settings
        open={!!settings}
        destination={typeof settings === 'string' ? settings : undefined}
        bindings={bindings}
        bindingsSaved={bindingsSaved}
        onBindingsChange={(next) => {
          setBindings(next)
          setBindingsSaved(preferencesService.saveShortcuts(next))
        }}
        onClose={() => setSettings(false)}
        value={preferences}
        mode={mode}
        themes={themes}
        onThemes={setThemes}
        preview={setPreview}
        onChange={savePreferences}
        notify={notify}
      />
      <Dialog open={!!info} onClose={() => setInfo(null)} fullWidth maxWidth="sm">
        <DialogTitle className="dialog-title">
          {info === 'profile' ? '个人' : info === 'members' ? '群聊成员' : '帮助'}
          <Action label="关闭对话框" icon="close" onClick={() => setInfo(null)} />
        </DialogTitle>
        <DialogContent>
          {info === 'members' &&
            data.agents.map((a) => (
              <div className="member-row" key={a.id}>
                <AgentAvatar agent={a} />
                <strong>
                  {a.name} · {a.role}
                </strong>
                <span>{a.cli} · Agent</span>
              </div>
            ))}
          {info === 'profile' && (
            <form
              className="profile-form"
              onSubmit={(e) => {
                e.preventDefault()
                const savedName = nameDraft.trim()
                setUserName(savedName)
                preferencesService.setUserName(savedName)
                setInfo(null)
                notify('个人资料已更新')
              }}
            >
              <AgentAvatar size={36} />
              <TextField
                label="显示名称"
                value={nameDraft}
                onChange={(e) => setNameDraft(e.target.value)}
                required
              />
              <p className="muted">本机用户</p>
              <Button type="submit" variant="contained" disabled={!nameDraft.trim()}>
                保存
              </Button>
            </form>
          )}
          {info === 'help' && (
            <div className="help-content">
              <h3>Rein</h3>
              <p>
                在左侧切换项目、需求、Spec 或 Agent。拖动中间分隔线可调整宽度，也可聚焦分隔线后使用左右方向键；按 ⌘K / Ctrl+K 可快速搜索项目与需求。
              </p>
              <p>
                在 Spec 工作区与主 Agent 审阅需求、设计与任务计划；点击 Todo 任务可打开详情查看 Agent 会话、实时文件变更与交接产物。
              </p>
              <p>
                Enter 发送消息，Shift + Enter 换行；Agent 运行中可使用 Ctrl / ⌘ + Enter 立即发送指导（Steer）。
              </p>
              <Alert severity="info">
                所有项目、Spec、Todo、会话历史与 OpenViking 记忆均由本机 reind 持久化管理，并可通过 rein CLI 与 Console 同步操作。
              </Alert>
            </div>
          )}
        </DialogContent>
      </Dialog>
      <Dialog
        open={createStatus !== null}
        onClose={() => setCreateStatus(null)}
        fullWidth
        maxWidth="xs"
      >
        <DialogTitle className="dialog-title">
          新建任务
          <Action label="关闭新建任务" icon="close" onClick={() => setCreateStatus(null)} />
        </DialogTitle>
        <DialogContent>
          <form
            className="create-task-form"
            onSubmit={async (e) => {
              e.preventDefault()
              if (createStatus && taskTitle.trim()) {
                try {
                  await reinService.createTask(
                    scope.requirementId ??
                      data.requirements.find((r) => r.projectId === currentProjectId)?.id ??
                      '',
                    taskTitle.trim(),
                    taskRole,
                  )
                  setCreateStatus(null)
                  notify('任务已创建')
                } catch (error) {
                  notify(error instanceof Error ? error.message : '创建任务失败')
                }
              }
            }}
          >
            <p className="muted">
              {scope.title} · {createStatus && statusLabels[createStatus]}
            </p>
            <div className="create-task-type">
              任务类型
              <Select
                inputProps={{ 'aria-label': '任务类型' }}
                value={taskRole}
                onChange={(event) => setTaskRole(event.target.value as QueueRole)}
              >
                <MenuItem value="coding">Coding · 开发任务</MenuItem>
                <MenuItem value="review">Review · 验证任务</MenuItem>
              </Select>
            </div>
            <TextField
              label="任务名称"
              autoFocus
              required
              fullWidth
              value={taskTitle}
              onChange={(e) => setTaskTitle(e.target.value)}
            />
            <Button type="submit" variant="contained" disabled={!taskTitle.trim()}>
              创建任务
            </Button>
          </form>
        </DialogContent>
      </Dialog>
      {entityEditor && (
        <EntityDialog
          key={`${entityEditor.kind}-${entityEditor.spec?.id ?? entityEditor.project?.id ?? entityEditor.requirement?.id ?? entityEditor.projectId ?? 'new'}`}
          editor={entityEditor}
          onClose={() => setEntityEditor(null)}
          onSaved={(result) => {
            const editing = Boolean(
              entityEditor.spec || entityEditor.project || entityEditor.requirement && entityEditor.kind !== 'spec',
            )
            if (result.kind === 'spec') {
              if (!editing || scope.specId === result.id) {
                changeScope({
                  id: result.id,
                  title: `${entityEditor.requirement!.title} - ${result.name}`,
                  label: 'Spec',
                  projectId: result.projectId,
                  requirementId: entityEditor.requirement!.id,
                  specId: result.id,
                })
              }
            }
            setEntityEditor(null)
            if (result.kind === 'requirement' && (!editing || scope.id === result.id))
              changeScope({
                id: result.id,
                title: result.name,
                label: '当前需求',
                projectId: result.projectId,
                requirementId: result.id,
              })
            else if (result.kind === 'project' && !editing)
              changeScope({
                id: 'overview',
                title: '选择需求或 Agent',
                label: '当前项目',
                projectId: result.id,
              })
          }}
          onDeleted={(result) => {
            if (
              (result.kind === 'project' &&
                (scope.projectId === result.id || currentProjectId === result.id)) ||
              (result.kind === 'requirement' &&
                (scope.requirementId === result.id || currentRequirementId === result.id))
            ) {
              changeScope(defaultScope)
            }
            notify(`${result.kind === 'project' ? '项目' : '需求'}已删除`)
          }}
        />
      )}
      {configuredAgent && (
        <AgentSettings
          key={configuredAgent === 'new' ? 'new' : configuredAgent.id}
          agent={configuredAgent === 'new' ? undefined : configuredAgent}
          onClose={() => setConfiguredAgent(null)}
          onSaved={(agent) => {
            setScope((previous) =>
              previous.agentId === agent.id ? { ...previous, title: agent.name } : previous,
            )
            if (configuredAgent === 'new') {
              setConfiguredAgent(null)
              notify(`Agent 已保存，可在 Agent 设置中上线或使用 rein agent up ${agent.name}`)
            }
          }}
          onDeleted={(name) => {
            if (scope.agentId === name) changeScope(defaultScope)
            notify(`Agent「${name}」已删除`)
          }}
        />
      )}
      {snackbar}
    </div>
  )
  const specVisible =
    !selectedTask && !(compact && mobileNav) && (!mobile || mobilePanel === 'tasks')
  return (
    <ThemeProvider theme={mui}>
      <CssBaseline />
      <NodeStatusProvider
        data={data}
        userName={userName}
        viewedTaskId={selectedTask}
        viewedSpecId={specVisible ? selectedSpec?.id : undefined}
        notifications={preferences}
      >
        {workspace}
        {searchOpen && (
          <QuickSearch
            data={data}
            recent={recent}
            bindings={bindings}
            onOpen={changeScope}
            onClose={() => setSearchOpen(false)}
            onCreateProject={() => setEntityEditor({ kind: 'project' })}
            onCreate={(projectId) => setEntityEditor({ kind: 'requirement', projectId })}
            onCreateAgent={() => setConfiguredAgent('new')}
          />
        )}
      </NodeStatusProvider>
    </ThemeProvider>
  )
}
