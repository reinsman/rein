import type { AppData, ChatScope } from '../types'
import { AgentChat } from './AgentChat'
import { GroupChat } from './GroupChat'
import { Icon } from './shared'

interface Props {
  data: AppData
  scope: ChatScope
  onTask: (id: string) => void
  notify: (message: string) => void
  sendMode: string
  userName: string
  onSettings: () => void
  canSplitChat: boolean
  onForkVisibilityChange: (open: boolean) => void
  onSessionsDeleted: () => void
}

export function Chat({
  data,
  scope,
  onTask,
  notify,
  sendMode,
  userName,
  onSettings,
  canSplitChat,
  onForkVisibilityChange,
  onSessionsDeleted,
}: Props) {
  const agent = data.agents.find((agent) => agent.id === scope.agentId)
  if (agent?.hubManaged) {
    return (
      <AgentChat
        key={`${agent.id}:${scope.sessionId ?? ''}`}
        initialSession={scope.sessionId}
        agent={agent}
        userName={userName}
        sendMode={sendMode}
        canSplitChat={canSplitChat}
        onForkVisibilityChange={onForkVisibilityChange}
        onSessionsDeleted={onSessionsDeleted}
      />
    )
  }
  if (scope.requirementId) {
    return (
      <GroupChat
        key={scope.requirementId}
        requirementId={scope.requirementId}
        title={scope.title}
        agents={data.agents}
        workflow={data.workflow}
        onTask={onTask}
        notify={notify}
        sendMode={sendMode}
        userName={userName}
        onSettings={onSettings}
      />
    )
  }
  return (
    <section className="chat-panel" aria-label="群聊">
      <header className="panel-header">
        <Icon name="people" />
        <h1>{scope.title}</h1>
      </header>
      <div className="empty-message">
        <p>从左侧选择需求或 Agent</p>
      </div>
    </section>
  )
}
