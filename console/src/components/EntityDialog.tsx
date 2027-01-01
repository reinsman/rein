import { useId, useState } from 'react'
import {
  Alert,
  Button,
  Dialog,
  DialogActions,
  DialogContent,
  DialogTitle,
  TextField,
  Radio,
  IconButton,
  ListItemButton,
} from '@mui/material'
import type { Project, Requirement } from '../types'
import { reinService } from '../services/reinService'
import { Action, Icon } from './shared'
import { workflowService } from '../services/workflow'
import type { SpecKind, SpecNode } from '../services/workflow'
import { FolderOpen, Sparkles, Wrench } from 'lucide-react'

declare global {
  interface Window {
    __REIN_PICK_DIRECTORY__?: () => Promise<string | null>
  }
}

export interface EntityEditor {
  kind: 'project' | 'requirement' | 'spec'
  project?: Project
  requirement?: Requirement
  spec?: SpecNode
  projectId?: string
}
export function EntityDialog({
  editor,
  onClose,
  onSaved,
  onDeleted,
}: {
  editor: EntityEditor
  onClose: () => void
  onSaved: (result: {
    kind: 'project' | 'requirement' | 'spec'
    id: string
    projectId: string
    name: string
  }) => void
  onDeleted?: (result: { kind: 'project' | 'requirement'; id: string }) => void
}) {
  const [name, setName] = useState(
    editor.kind === 'spec'
      ? (editor.spec?.title ?? '')
      : (editor.project?.name ?? editor.requirement?.title ?? ''),
  )
  const [description, setDescription] = useState(
    editor.kind === 'spec'
      ? ''
      : (editor.project?.description ?? editor.requirement?.description ?? ''),
  )
  const [customInstructions, setCustomInstructions] = useState(
    editor.project?.custom_instructions ?? '',
  )
  const [directories, setDirectories] = useState(editor.project?.directories ?? [])
  const [picking, setPicking] = useState(false)
  const pickDirectory = window.__REIN_PICK_DIRECTORY__

  async function chooseDirectory(index?: number) {
    if (!pickDirectory) {
      setDirectories((previous) => [...previous, ''])
      return
    }
    setPicking(true)
    try {
      const path = await pickDirectory()
      if (path === null) return
      if (directories.some((value, i) => i !== index && value === path)) {
        setError('该工作目录已添加。')
        return
      }
      setError('')
      setDirectories((previous) =>
        index === undefined
          ? [...previous, path]
          : previous.map((value, i) => (i === index ? path : value)),
      )
    } catch {
      setError('无法打开系统目录选择框，请手动填写路径。')
      if (index === undefined) setDirectories((previous) => [...previous, ''])
    } finally {
      setPicking(false)
    }
  }

  const [preferred, setPreferred] = useState(() =>
    Math.max(
      0,
      editor.project?.directories?.indexOf(editor.project.preferred_directory ?? '') ?? 0,
    ),
  )
  const [error, setError] = useState('')
  const [saving, setSaving] = useState(false)
  const [specKind, setSpecKind] = useState<SpecKind>('feature')
  const [category, setCategory] = useState<'basic' | 'directories' | 'instructions'>('basic')
  const fieldId = useId()
  const project = editor.kind === 'project'
  const editingSpec = editor.kind === 'spec' && !!editor.spec
  const creatingSpec = editor.kind === 'spec' && !editor.spec
  const editing =
    editingSpec || (editor.kind !== 'spec' && !!(editor.project || editor.requirement))
  const title = editingSpec
    ? '重命名 Spec'
    : `${editing ? '编辑' : '新建'}${project ? '项目' : editor.kind === 'spec' ? 'Spec' : '需求'}`
  const projectCategories = {
    basic: {
      label: '基本设置',
      icon: 'settings',
      description: '设置项目名称与目标，需求和任务归属于此项目。',
    },
    directories: {
      label: '工作目录',
      icon: 'computer',
      description:
        '未配置外部目录时，Rein 会自动使用项目托管工作区（群聊、Spec 与任务共享）；也可绑定本机目录，首选目录用于启动 Agent。',
    },
    instructions: {
      label: '自定义指令',
      icon: 'doc',
      description: '为项目设置回复语言、代码约定或验证要求。保存后的修改只对新会话生效。',
    },
  } as const
  return (
    <Dialog
      open
      onClose={saving ? undefined : onClose}
      fullWidth
      maxWidth={project ? false : creatingSpec ? 'sm' : 'xs'}
      className={
        project
          ? 'settings-dialog project-config-dialog'
          : `entity-dialog ${creatingSpec ? 'spec-builder-dialog' : ''}`
      }
      slotProps={
        project
          ? {
              paper: {
                sx: {
                  width: 1040,
                  maxWidth: 'calc(100vw - 32px)',
                  height: 720,
                  maxHeight: 'calc(100dvh - 32px)',
                  margin: 2,
                },
              },
            }
          : undefined
      }
      aria-labelledby={`${fieldId}-title`}
    >
      <form
        className={project ? 'project-config-form' : undefined}
        noValidate={project}
        onSubmit={async (e) => {
          e.preventDefault()
          if (project && directories.some((directory) => !directory.trim())) {
            setCategory('directories')
            setError('请填写工作目录，或移除空白目录。')
            return
          }
          setSaving(true)
          setError('')
          try {
            if (editingSpec) {
              const updated = await reinService.updateSpec(editor.spec!.id, name.trim())
              onSaved({
                kind: 'spec',
                id: updated.id,
                projectId: editor.projectId!,
                name: updated.title,
              })
            } else if (editor.kind === 'spec') {
              const { spec } = await workflowService.createSpec(
                editor.requirement!.id,
                name,
                description,
                specKind,
              )
              await reinService.refreshWorkflow()
              onSaved({ kind: 'spec', id: spec.id, projectId: editor.projectId!, name: spec.title })
            } else if (project) {
              const result = await reinService.saveProject({
                id: editor.project?.id,
                name,
                description,
                custom_instructions: customInstructions,
                directories,
                preferred_directory: directories[preferred] ?? null,
              })
              onSaved({ kind: 'project', id: result.id, projectId: result.id, name: result.name })
            } else {
              const result = await reinService.saveRequirement(editor.projectId!, {
                original: editor.requirement,
                name,
                description,
              })
              onSaved({
                kind: 'requirement',
                id: result.id,
                projectId: result.projectId,
                name: result.title,
              })
            }
          } catch (err) {
            setError((err as Error).message)
          } finally {
            setSaving(false)
          }
        }}
      >
        <DialogTitle
          className={project ? 'settings-title' : 'dialog-title'}
          id={`${fieldId}-heading`}
        >
          <span id={`${fieldId}-title`}>{title}</span>
          <Action label={`关闭${title}`} icon="close" onClick={onClose} />
        </DialogTitle>
        <div className={project ? 'settings-body' : undefined}>
          {project && (
            <nav className="settings-nav" aria-label="项目配置分类">
              {(['basic', 'directories', 'instructions'] as const).map((key) => (
                <ListItemButton
                  key={key}
                  component="button"
                  type="button"
                  selected={category === key}
                  aria-current={category === key ? 'true' : undefined}
                  onClick={() => setCategory(key)}
                >
                  <Icon name={projectCategories[key].icon} />
                  {projectCategories[key].label}
                </ListItemButton>
              ))}
              <span className="spacer" />
              <small>{editor.project?.name ?? '新建项目'}</small>
            </nav>
          )}
          <DialogContent className={project ? 'settings-content' : 'entity-fields'}>
            {project && (
              <>
                <h2 id={`${fieldId}-category`}>{projectCategories[category].label}</h2>
                <p id={`${fieldId}-category-description`} className="settings-description">
                  {projectCategories[category].description}
                </p>
              </>
            )}
            {creatingSpec && (
              <p className="spec-builder-intro">
                描述你想做的事，与主 Agent 一起确认需求、设计和任务计划。
              </p>
            )}
            <div
              hidden={project && category !== 'basic'}
              className={project ? 'settings-fields' : 'entity-basic-fields'}
            >
              <div className={project ? 'setting-row project-name-row' : 'entity-field'}>
                <div>
                  <label htmlFor={`${fieldId}-name`}>
                    {project ? '项目名称' : editor.kind === 'spec' ? 'Spec 名称' : '需求名称'}
                  </label>
                </div>
                <div className={project ? 'setting-control' : undefined}>
                  <TextField
                    id={`${fieldId}-name`}
                    placeholder={
                      project
                        ? '输入项目名称'
                        : editor.kind === 'spec'
                          ? '为这个 Spec 起个名字'
                          : '输入需求名称'
                    }
                    autoFocus
                    required
                    fullWidth
                    sx={project ? { maxWidth: 280, marginRight: 'auto' } : undefined}
                    value={name}
                    disabled={saving}
                    onChange={(e) => setName(e.target.value)}
                    slotProps={{ htmlInput: { maxLength: 80 } }}
                  />
                </div>
              </div>
              {!editingSpec && (
                <div className={project ? 'setting-row' : 'entity-field'}>
                  <div>
                    <label htmlFor={`${fieldId}-description`}>
                      {creatingSpec ? '你想做什么？' : '描述'}
                    </label>
                    {project && <p>简要说明项目目标，帮助明确需求范围。</p>}
                  </div>
                  <div className={project ? 'setting-control' : undefined}>
                    <TextField
                      id={`${fieldId}-description`}
                      placeholder={
                        project
                          ? '简要描述项目目标…'
                          : creatingSpec
                            ? '例如：添加 Google 登录，或修复导出大文件时崩溃的问题。'
                            : '简要描述需求目标…'
                      }
                      multiline
                      minRows={creatingSpec ? 4 : 3}
                      maxRows={project ? 6 : undefined}
                      required={creatingSpec}
                      disabled={saving}
                      fullWidth
                      value={description}
                      onChange={(e) => setDescription(e.target.value)}
                      slotProps={{ htmlInput: { maxLength: creatingSpec ? 12000 : 1000 } }}
                    />
                  </div>
                </div>
              )}
            </div>
            {creatingSpec && (
              <fieldset className="spec-kind-options" disabled={saving}>
                <legend>这属于哪类工作？</legend>
                {(
                  [
                    ['feature', '构建新东西', '梳理需求，设计方案，拆分任务。', Sparkles],
                    ['bugfix', '修复 bug', '复现问题，分析根因，规划修复。', Wrench],
                  ] as const
                ).map(([kind, label, detail, Glyph]) => (
                  <label key={kind} className={specKind === kind ? 'selected' : ''}>
                    <input
                      type="radio"
                      name={`${fieldId}-kind`}
                      value={kind}
                      checked={specKind === kind}
                      aria-label={label}
                      onChange={() => setSpecKind(kind)}
                    />
                    <span>
                      <strong>
                        <Glyph size={17} aria-hidden="true" />
                        {label}
                      </strong>
                      <span>{detail}</span>
                    </span>
                  </label>
                ))}
              </fieldset>
            )}
            {project && (
              <div className="entity-field" hidden={category !== 'directories'}>
                <div className="project-directory-heading">
                  <label id={`${fieldId}-directories`}>工作目录</label>
                  <Button
                    disabled={saving || picking}
                    startIcon={<Icon name="plus" />}
                    onClick={() => void chooseDirectory()}
                  >
                    添加工作目录
                  </Button>
                </div>
                <p className="project-directory-note">
                  可选：{pickDirectory ? '选择本机文件夹' : '填写本机绝对路径'}
                  作为项目目录，第一个目录默认为首选，可点击圆点切换；留空则使用下方默认托管工作区。
                </p>
                {directories.length === 0 && (
                  <div className="project-managed-workspace">
                    <div className="project-managed-workspace-header">
                      <strong>默认托管工作区</strong>
                      <span>自动管理</span>
                    </div>
                    <code>{reinService.managedProjectWorkspace(editor.project?.id)}</code>
                    <p>
                      首次在该项目发起群聊、Spec 或任务时自动创建，供项目内所有 Agent
                      共享。删除项目时会同步清理，不会影响外部目录。
                    </p>
                  </div>
                )}
                <div
                  className="project-directory-list"
                  role="radiogroup"
                  aria-labelledby={`${fieldId}-directories`}
                >
                  {directories.map((directory, index) => (
                    <div className="project-directory-row" key={index}>
                      <Radio
                        size="small"
                        name={`${fieldId}-preferred`}
                        checked={preferred === index}
                        onChange={() => setPreferred(index)}
                        disabled={saving || picking}
                        slotProps={{ input: { 'aria-label': `首选工作目录 ${index + 1}` } }}
                      />
                      <TextField
                        required
                        fullWidth
                        disabled={saving || picking}
                        placeholder="/Users/you/project"
                        value={directory}
                        onChange={(e) =>
                          setDirectories((previous) =>
                            previous.map((value, i) => (i === index ? e.target.value : value)),
                          )
                        }
                        slotProps={{ htmlInput: { 'aria-label': `工作目录 ${index + 1}` } }}
                      />
                      {pickDirectory && (
                        <IconButton
                          aria-label={`选择工作目录 ${index + 1}`}
                          title="选择文件夹"
                          disabled={saving || picking}
                          onClick={() => void chooseDirectory(index)}
                        >
                          <FolderOpen size={16} />
                        </IconButton>
                      )}
                      <IconButton
                        aria-label={`移除工作目录 ${index + 1}`}
                        disabled={saving || picking}
                        onClick={() => {
                          setDirectories((previous) => previous.filter((_, i) => i !== index))
                          setPreferred((previous) =>
                            previous === index ? 0 : previous > index ? previous - 1 : previous,
                          )
                        }}
                      >
                        <Icon name="close" />
                      </IconButton>
                    </div>
                  ))}
                </div>
              </div>
            )}
            {project && category === 'instructions' && (
              <TextField
                fullWidth
                multiline
                minRows={6}
                maxRows={10}
                value={customInstructions}
                disabled={saving}
                onChange={(e) => setCustomInstructions(e.target.value)}
                slotProps={{
                  htmlInput: {
                    'aria-labelledby': `${fieldId}-category`,
                    'aria-describedby': `${fieldId}-category-description`,
                    maxLength: 4000,
                  },
                }}
              />
            )}
            {error && <Alert severity="error">{error}</Alert>}
          </DialogContent>
        </div>
        <DialogActions
          className={project ? 'settings-status project-config-actions' : 'entity-actions'}
        >
          {project && <span>配置保存在本机 · 未配目录时自动使用项目托管工作区</span>}
          {editing && (editor.kind === 'project' || editor.kind === 'requirement') && (
            <Button
              variant="outlined"
              color="error"
              disabled={saving}
              onClick={async () => {
                const targetName =
                  editor.kind === 'project' ? editor.project!.name : editor.requirement!.title
                const label = editor.kind === 'project' ? '项目' : '需求'
                const extra =
                  editor.kind === 'project'
                    ? '同时会清理该项目的默认托管工作区（不会删除外部工作目录）。'
                    : ''
                if (
                  !window.confirm(
                    `确定删除${label}「${targetName}」及其关联的 Spec 和任务吗？${extra}此操作不可撤销。`,
                  )
                )
                  return
                setSaving(true)
                setError('')
                try {
                  if (editor.kind === 'project') {
                    await reinService.deleteProject(editor.project!.id)
                    onDeleted?.({ kind: 'project', id: editor.project!.id })
                  } else {
                    await reinService.deleteRequirement(editor.requirement!.id)
                    onDeleted?.({ kind: 'requirement', id: editor.requirement!.id })
                  }
                  onClose()
                } catch (failure) {
                  setError(failure instanceof Error ? failure.message : `删除${label}失败`)
                } finally {
                  setSaving(false)
                }
              }}
            >
              删除{editor.kind === 'project' ? '项目' : '需求'}
            </Button>
          )}
          <Button variant="outlined" disabled={saving} onClick={onClose}>
            取消
          </Button>
          <Button
            type="submit"
            variant="contained"
            disabled={saving || picking || !name.trim() || (creatingSpec && !description.trim())}
          >
            {saving
              ? creatingSpec
                ? '正在开始…'
                : '正在保存…'
              : creatingSpec
                ? '开始对话'
                : editing
                  ? '保存'
                  : '创建'}
          </Button>
        </DialogActions>
      </form>
    </Dialog>
  )
}
