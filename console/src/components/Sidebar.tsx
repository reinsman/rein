import { Moon, Sun } from 'lucide-react'
import { Button } from './ui/button'
import type { Decoration, Mode } from '../appearance'
import { ReinLogo } from './ReinLogo'
import { useEffect, useId, useRef, useState, type ReactNode } from 'react'
import { sseHub } from '../services/sseHub'
import { Divider, IconButton, ListItemButton, Tooltip } from '@mui/material'
import type { Agent, AppData, ChatScope, Project, Requirement } from '../types'
import type { SpecNode } from '../services/workflow'
import { Action, AgentAvatar, Icon, StatusDot } from './shared'
import { AgentLabels } from './AgentLabels'
import { NodeMention, NodeStatus } from './NodeStatus'

import { reinService } from '../services/reinService'

interface Props {
  mode: Mode
  onToggleMode: () => void
  decoration?: Decoration
  data: AppData
  scope: ChatScope
  currentProjectId: string
  currentRequirementId?: string
  onScope: (scope: ChatScope) => void
  onTask: (id: string) => void
  onHide: () => void
  onSearch: () => void
  onAccount: (el: HTMLElement) => void
  onProject: (project?: Project) => void
  onRequirement: (projectId: string, requirement?: Requirement) => void
  onSpec: (requirement: Requirement) => void
  onEditSpec: (requirement: Requirement, spec: SpecNode) => void
  onDeleteSpec: (requirement: Requirement, spec: SpecNode) => void
  onAgentSettings: (agent: Agent) => void
  onCreateAgent: () => void
  notify: (text: string) => void
  userName: string
}

const connections = [
  { title: 'GitHub', icon: '/icons/connector-github.svg' },
  { title: 'ONES', icon: '/icons/connector-ones.png' },
]

function TreeTitle({ text }: { text: string }) {
  const label = useRef<HTMLSpanElement>(null)
  const [open, setOpen] = useState(false)

  return (
    <Tooltip
      placement="right"
      disableInteractive
      title={text}
      open={open}
      onOpen={() => {
        // Measure after the row has made space for its hover actions.
        const el = label.current
        setOpen(!!el && el.scrollWidth > el.clientWidth)
      }}
      onClose={() => setOpen(false)}
      slotProps={{ tooltip: { sx: { overflowWrap: 'anywhere' } } }}
    >
      <span ref={label} className="nav-text">{text}</span>
    </Tooltip>
  )
}

function SidebarRoster({
  title,
  addLabel,
  onAdd,
  children,
}: {
  title: string
  addLabel: string
  onAdd: () => void
  children: ReactNode
}) {
  const [open, setOpen] = useState(true)
  const listId = useId()
  return (
    <section className="sidebar-roster" aria-label={title}>
      <div className="roster-header">
        <button
          className="roster-toggle"
          type="button"
          aria-expanded={open}
          aria-controls={listId}
          onClick={() => setOpen(!open)}
        >
          <span className={`tree-chevron ${open ? 'expanded' : ''}`}>
            <Icon name="down" />
          </span>
          {title}
        </button>
        <Action label={addLabel} icon="plus" className="quiet-action" onClick={onAdd} />
      </div>
      <div id={listId} className="sidebar-roster-list" hidden={!open}>
        {children}
      </div>
    </section>
  )
}

type PendingAction = {
  id: string
  kind: 'waiting_approval' | 'waiting_input' | 'group_confirmation'
  project?: string
  agent?: string
  directory?: string
  session_id?: string
  task_id?: string
  spec_id?: string
  requirement_id?: string
  title?: string
  since?: number
}

const actionLabels = {
  waiting_approval: '工具审批',
  waiting_input: '用户提问',
  group_confirmation: '群聊确认',
}

function PendingActions({ data, onScope, onTask }: Pick<Props, 'data' | 'onScope' | 'onTask'>) {
  const [items, setItems] = useState<PendingAction[]>([])
  const [now, setNow] = useState(Date.now)
  useEffect(() => sseHub.subscribeGlobal('pending-actions', (raw) => {
    const snapshot = JSON.parse(raw)
    if (Array.isArray(snapshot)) {
      setItems(snapshot.filter((item) => Object.hasOwn(actionLabels, item.kind)))
    }
  }), [])
  useEffect(() => {
    if (!items.length) return
    const timer = window.setInterval(() => setNow(Date.now()), 1000)
    return () => window.clearInterval(timer)
  }, [items.length])
  if (!items.length) return null
  function open(item: PendingAction) {
    const spec = data.workflow?.specs.find(s => s.id === item.spec_id)
    const task = data.workflow?.tasks.find(t => t.id === item.task_id)
    const requirement = data.requirements.find(r => r.id === (spec?.requirement_id ?? task?.requirement_id ?? item.requirement_id))
    if (requirement) {
      onScope({
        id: spec?.id ?? requirement.id,
        title: spec?.title ?? requirement.title,
        label: spec ? 'Spec' : '当前需求',
        projectId: requirement.projectId,
        requirementId: requirement.id,
        specId: spec?.id,
      })
      if (task) onTask(task.id)
    } else if (item.agent) {
      onScope({ id: `agent-${item.agent}`, title: item.agent, label: '私聊', agentId: item.agent, sessionId: item.session_id })
    }
  }
  return (
    <section aria-label="待处理" className="project-section">
      <div className="nav-label">待处理</div>
      {items.map(item => (
        <ListItemButton key={item.id} onClick={() => open(item)} sx={{ flexDirection:'column', alignItems:'flex-start', gap:0.25 }}>
          <strong>{actionLabels[item.kind]} · {item.agent ?? item.title ?? '群聊'}</strong>
          <small>{item.project ?? '私聊'}{item.since ? ` · 等待 ${Math.max(0, Math.floor((now - item.since) / 1000))} 秒` : ''}</small>
          {item.directory && <small style={{overflowWrap:'anywhere'}}>{item.directory}</small>}
        </ListItemButton>
      ))}
    </section>
  )
}

export function Sidebar({
  mode,
  onToggleMode,
  decoration,
  data,
  scope,
  currentProjectId,
  onScope,
  onTask,
  onHide,
  onSearch,
  onAccount,
  onProject,
  onRequirement,
  onSpec,
  onEditSpec,
  onDeleteSpec,
  onAgentSettings,
  onCreateAgent,
  notify,
  userName,
}: Props) {
  const [expanded, setExpanded] = useState<Record<string, boolean>>({ gatewaykit: true })
  const [visibleCount, setVisibleCount] = useState(5)
  const visibleProjects = data.projects.filter(
    (project, index) => index < visibleCount || project.id === currentProjectId,
  )
  const modeLabel = mode === 'dark' ? '切换到浅色模式' : '切换到深色模式'
  const art = decoration ? 'url("' + decoration.image + '")' : undefined
  const showConnectionNotice = () => notify('正在设计')
  return (
    <aside className="sidebar" aria-label="项目导航">
      {decoration && (
        <div
          aria-hidden="true"
          className="sidebar-art"
          style={{
            opacity: decoration.opacity / 100,
            ...(decoration.tint === 'original'
              ? {
                  backgroundImage: art,
                  backgroundSize: decoration.size + '% auto',
                  backgroundPosition: decoration.position,
                }
              : {
                  maskImage: art,
                  maskSize: decoration.size + '% auto',
                  maskPosition: decoration.position,
                  backgroundColor:
                    decoration.tint === 'primary' ? 'var(--primary)' : 'var(--rein-accent)',
                }),
          }}
        />
      )}
      <div className="workspace-header">
        <div className="workspace-select">
          <ReinLogo />
          <span>Rein</span>
        </div>
        <Action label="收起侧栏" icon="collapse" className="sidebar-toggle" onClick={onHide} />
        <Action label="快速搜索" icon="search" className="quiet-action" onClick={onSearch} />
      </div>
      <div className="sidebar-scroll">
        <nav className="navigation" aria-label="项目与对话">
          <PendingActions data={data} onScope={onScope} onTask={onTask} />
          <section className="project-section" aria-label="项目">
            <div className="nav-label">
              <span>项目</span>
              <Action
                label="新建项目"
                icon="plus"
                className="quiet-action"
                onClick={() => onProject()}
              />
            </div>
            {data.projectError && (
              <p className="hub-roster-error" role="alert">
                无法读取项目：{data.projectError}
                <button onClick={() => void reinService.refreshProjects()}>重试</button>
              </p>
            )}
            <div className="project-list" role="region" aria-label="项目列表" tabIndex={0}>
              {visibleProjects.map((project) => {
                const requirements = data.requirements.filter((r) => r.projectId === project.id)
                const open = expanded[project.id] ?? project.id === currentProjectId
                return (
                  <div className="project-tree" key={project.id} data-project-id={project.id}>
                    <div className="tree-row project-row">
                      <ListItemButton
                        component="button"
                        className="project-toggle"
                        aria-label={`${open ? '收起' : '展开'}项目 ${project.name}`}
                        aria-expanded={open}
                        onClick={() => setExpanded((prev) => ({ ...prev, [project.id]: !open }))}
                      >
                        <span className={`tree-chevron ${open ? 'expanded' : ''}`}>
                          <Icon name="down" />
                        </span>
                        <Icon name="project" />
                        <TreeTitle text={project.name} />
                      </ListItemButton>
                      <Action
                        label={`编辑项目 ${project.name}`}
                        icon="edit"
                        className="project-edit quiet-action"
                        onClick={() => onProject(project)}
                      />
                    </div>
                    {open && (
                      <div className="project-children">
                        <div className="requirements-heading">
                          <span>需求</span>
                          <Action
                            label={`在${project.name}中新建需求`}
                            icon="plus"
                            className="quiet-action"
                            onClick={() => onRequirement(project.id)}
                          />
                        </div>
                        {requirements.map((requirement) => (
                          <div className="requirement-with-specs" key={requirement.id}>
                            <div className="tree-row requirement-row">
                              <ListItemButton
                                component="button"
                                className="tree-child"
                                aria-label={requirement.title}
                                aria-pressed={scope.id === requirement.id}
                                selected={scope.id === requirement.id}
                                onClick={() =>
                                  onScope({
                                    id: requirement.id,
                                    title: requirement.title,
                                    label: '当前需求',
                                    projectId: project.id,
                                    requirementId: requirement.id,
                                  })
                                }
                              >
                                <Icon name="requirement" />
                                <TreeTitle text={requirement.title} />
                                <NodeStatus requirementId={requirement.id} />
                                <NodeMention id={requirement.id} />
                              </ListItemButton>
                              <Action
                                label={`编辑需求 ${requirement.title}`}
                                icon="edit"
                                className="requirement-edit quiet-action"
                                onClick={() => onRequirement(project.id, requirement)}
                              />
                              <Action
                                label={`新建 Spec ${requirement.title}`}
                                icon="specAdd"
                                className="requirement-new-spec quiet-action"
                                onClick={() => onSpec(requirement)}
                              />
                            </div>
                            <div className="spec-tree">
                              {data.workflow?.spec_index
                                ?.filter((spec) => spec.requirement_id === requirement.id)
                                .map((spec) => (
                                  <div className="tree-row spec-row" key={spec.id}>
                                    <ListItemButton
                                      component="button"
                                      className="spec-item"
                                      aria-pressed={scope.specId === spec.id}
                                      selected={scope.specId === spec.id}
                                      aria-label={`打开 Spec ${spec.title}`}
                                      onClick={() =>
                                        onScope({
                                          id: spec.id,
                                          title: `${requirement.title} - ${spec.title}`,
                                          label: 'Spec',
                                          projectId: project.id,
                                          requirementId: requirement.id,
                                          specId: spec.id,
                                        })
                                      }
                                    >
                                      <Icon name="spec" />
                                      <TreeTitle text={spec.title} />
                                      <NodeStatus specId={spec.id} />
                                      <NodeMention id={spec.id} />
                                    </ListItemButton>
                                    <Action
                                      label={`重命名 Spec ${spec.title}`}
                                      icon="edit"
                                      className="spec-edit quiet-action"
                                      onClick={() => onEditSpec(requirement, spec)}
                                    />
                                    <Action
                                      label={`删除 Spec ${spec.title}`}
                                      icon="delete"
                                      className="spec-delete quiet-action"
                                      onClick={() => onDeleteSpec(requirement, spec)}
                                    />
                                  </div>
                                ))}
                              </div>
                            </div>
                          ))}
                      </div>
                    )}
                  </div>
                )
              })}
              {data.projects.length > visibleCount && (
                <button
                  className="show-more-projects"
                  onClick={() => setVisibleCount((count) => count + 3)}
                >
                  展示更多
                  <Icon name="down" />
                </button>
              )}
              {data.projects.length === 0 && <p className="projects-empty">暂无项目</p>}
            </div>
          </section>
        </nav>
        <div className="sidebar-rosters">
          <SidebarRoster title="连接" addLabel="新建连接" onAdd={showConnectionNotice}>
            <ul className="connection-list" aria-label="连接器">
              {connections.map(({ title, icon }) => (
                <li className="connection-row" key={title}>
                  <img src={icon} alt="" width={16} height={16} />
                  <span className="nav-text">{title}</span>
                  <Action
                    label={`${title}设置`}
                    icon="settings"
                    className="connection-settings-action"
                    onClick={showConnectionNotice}
                  />
                </li>
              ))}
            </ul>
          </SidebarRoster>
          <SidebarRoster title="Agents" addLabel="新建 Agent" onAdd={onCreateAgent}>
            {data.agentError && (
              <p className="hub-roster-error" role="alert">
                无法读取 Agent：{data.agentError}
                <button
                  onClick={() => {
                    void reinService.refreshAgents()
                  }}
                >
                  重试连接
                </button>
              </p>
            )}
            {!data.agents.length && !data.agentError && (
              <p className="hub-roster-empty">
                {data.agentLoading
                  ? '正在读取 Agent…'
                  : '暂无 Agent。请使用 rein agent add 或新建 Agent。'}
              </p>
            )}
            {data.agents.map((agent) => (
              <div className="agent-roster-row" key={agent.id}>
                <ListItemButton
                  component="button"
                  key={agent.id}
                  aria-label={`与${agent.name}对话`}
                  aria-pressed={scope.agentId === agent.id}
                  selected={scope.agentId === agent.id}
                  onClick={() =>
                    onScope({
                      id: `agent-${agent.id}`,
                      title: agent.name,
                      label: 'Agent 对话',
                      agentId: agent.id,
                    })
                  }
                >
                  <AgentAvatar agent={agent} size={20} />
                  <StatusDot online={agent.online} />
                  <span className="agent-roster-identity">
                    <span className="nav-text">{agent.name}</span>
                    <AgentLabels agent={agent} settings={data.workflow?.settings} />
                  </span>
                </ListItemButton>
                <Action
                  label={`${agent.name}设置`}
                  icon="settings"
                  className="agent-settings-action quiet-action"
                  onClick={() => onAgentSettings(agent)}
                />
              </div>
            ))}
          </SidebarRoster>
        </div>
      </div>
      <div className="account-footer">
        <Divider />
        <div className="account-row">
          <button
            className="account-button"
            aria-label="个人菜单"
            onClick={(e) => onAccount(e.currentTarget.parentElement!)}
          >
            <AgentAvatar size={28} />
            <span className="account-button-identity">
              <strong>{userName}</strong>
              <small>本机用户</small>
            </span>
          </button>
          <Button
            variant="ghost"
            size="icon"
            className="mode-toggle"
            aria-label={modeLabel}
            title={modeLabel}
            onClick={onToggleMode}
          >
            {mode === 'dark' ? <Sun size={17} /> : <Moon size={17} />}
          </Button>
        </div>
      </div>
    </aside>
  )
}

export function SidebarRail({
  data,
  scope,
  currentRequirementId,
  onScope,
  onHide,
  onSearch,
  onAccount,
}: Props) {
  const requirement = data.requirements.find((r) => r.id === currentRequirementId)
  const actions = [
    {
      label: '当前需求对话',
      title: requirement?.title ?? '此项目暂无需求',
      icon: 'requirement',
      active: scope.id === requirement?.id,
      disabled: !requirement,
      action: () =>
        requirement &&
        onScope({
          id: requirement.id,
          title: requirement.title,
          label: '当前需求',
          projectId: requirement.projectId,
          requirementId: requirement.id,
        }),
    },
  ]
  return (
    <aside className="sidebar-rail" aria-label="窄侧栏">
      <Action label="展开侧栏" icon="collapse" className="sidebar-toggle" onClick={onHide} />
      <nav aria-label="快捷对话">
        {!('__REIN_MACOS__' in window) && (
          <Action label="快速搜索" icon="search" className="quiet-action" onClick={onSearch} />
        )}
        {actions.map((item) => (
          <Tooltip key={item.label} title={`${item.label} · ${item.title}`} placement="right">
            <span>
              <IconButton
                aria-label={item.label}
                disabled={item.disabled}
                className={item.active ? 'rail-active' : ''}
                onClick={item.action}
              >
                <Icon name={item.icon} />
              </IconButton>
            </span>
          </Tooltip>
        ))}
      </nav>
      <button
        className="rail-account"
        aria-label="个人菜单"
        onClick={(e) => onAccount(e.currentTarget)}
      >
        <AgentAvatar size={28} />
      </button>
    </aside>
  )
}
