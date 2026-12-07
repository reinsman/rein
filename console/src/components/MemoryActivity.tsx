import { ChevronRight } from 'lucide-react'
import type { AppData } from '../types'
import { taskMessagePreview } from '../services/workflow'

const taskActivities = new Map([
  ['started', { label: '开始执行', tone: 'active' }],
  ['waiting', { label: '等待处理', tone: 'waiting' }],
  ['completed', { label: '执行结果', tone: 'active' }],
  ['stopped', { label: '执行停止', tone: 'neutral' }],
  ['dispatch_failed', { label: '启动失败', tone: 'error' }],
])
const activityLimit = 50
const activityTime = new Intl.DateTimeFormat('zh-CN', {
  year: 'numeric',
  month: '2-digit',
  day: '2-digit',
  hour: '2-digit',
  minute: '2-digit',
  hour12: false,
})

export function MemoryActivity({
  agentId,
  data,
  onTask,
}: {
  agentId: string
  data: AppData
  onTask: (id: string) => void
}) {
  const activities = (data.workflow?.messages ?? [])
    .filter((message) => message.agent_id === agentId && taskActivities.has(message.kind))
    .reverse()
    .sort((a, b) => b.created_at - a.created_at)
  const tasks = new Map(data.tasks.map((task) => [task.id, task]))
  const requirements = new Map(
    data.requirements.map((requirement) => [requirement.id, requirement]),
  )
  const projects = new Map(data.projects.map((project) => [project.id, project]))
  const specs = new Map(data.workflow?.specs.map((spec) => [spec.id, spec]))

  return (
    <>
      {data.workflowError && (
        <p className="memory-status" role="status">
          无法更新任务活动，请刷新重试。
        </p>
      )}
      {activities.length ? (
        <ol className="memory-activity-list" role="list" aria-label="任务活动时间线">
          {activities.slice(0, activityLimit).map((message) => {
            const task = tasks.get(message.task_id)
            const result =
              message.kind === 'completed' &&
              message.run_id &&
              message.run_id === task?.queue?.last_run_id
                ? task.queue.result
                : undefined
            const activity = result
              ? result.outcome === 'passed'
                ? { label: '已完成', tone: 'success' }
                : { label: '结果未通过', tone: 'error' }
              : taskActivities.get(message.kind)!
            const requirement = requirements.get(message.requirement_id)
            const project = requirement && projects.get(requirement.projectId)
            const spec = message.spec_id && specs.get(message.spec_id)
            const scope = [project?.name, requirement?.title, spec ? spec.title : undefined]
              .filter(Boolean)
              .join(' / ')
            const time = new Date(message.created_at)
            const content =
              task && message.kind === 'started'
                ? ''
                : (result?.summary ?? taskMessagePreview(message, data.workflow).content)
            return (
              <li key={message.id} className="memory-activity-entry" data-tone={activity.tone}>
                <article className="memory-activity-card">
                  <div className="memory-activity-meta">
                    <span>{activity.label}</span>
                    <time dateTime={time.toISOString()}>{activityTime.format(time)}</time>
                  </div>
                  <h3>
                    {task ? (
                      <button
                        className="memory-activity-task"
                        type="button"
                        aria-label={`查看任务 ${task.title}`}
                        onClick={() => onTask(task.id)}
                      >
                        <span>{task.title}</span>
                        <ChevronRight size={14} aria-hidden="true" />
                      </button>
                    ) : (
                      '任务记录'
                    )}
                  </h3>
                  {scope && <p className="memory-activity-scope">{scope}</p>}
                  {content && <p className="memory-activity-summary">{content}</p>}
                </article>
              </li>
            )
          })}
        </ol>
      ) : (
        !data.workflowError && (
          <p className="memory-status" role="status">
            {data.workflow ? '暂无任务活动。' : '正在加载任务活动…'}
          </p>
        )
      )}
      {activities.length > activityLimit && (
        <p className="memory-status">显示最近 {activityLimit} 条任务活动。</p>
      )}
    </>
  )
}
