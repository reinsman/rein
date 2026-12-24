import { useEffect, useId, useState } from 'react'
import {
  Alert,
  Button,
  ButtonBase,
  IconButton,
  InputAdornment,
  TextField,
  Tooltip,
} from '@mui/material'
import { ChevronDown, CircleCheck, CircleX, Plus, Trash2 } from 'lucide-react'
import { request } from '../services/localService'
import { Row } from './Settings'

export type DecisionHeader = { name: string; value: string }
type DecisionConfig = {
  enabled: boolean
  require_confirmation: boolean
  url: string
  api_key_hint: string | null
  model: string
  headers: DecisionHeader[]
}
type ConnectionTest = {
  healthy: boolean
  error?: string
  checks: { request: string; http_status: number | null; output: string; error: string | null }[]
}

const DEFAULT_HEADERS: DecisionHeader[] = [{ name: 'ark-beta-systemone-api', value: 'true' }]

function headersEqual(a: DecisionHeader[], b: DecisionHeader[]) {
  return (
    a.length === b.length &&
    a.every((entry, index) => entry.name === b[index].name && entry.value === b[index].value)
  )
}

function normalizeHeaders(headers: DecisionHeader[]) {
  return headers.map((entry) => ({
    name: entry.name.trim(),
    value: entry.value.trim(),
  }))
}

export function DecisionSettings({
  notify,
  onDirty,
}: {
  notify: (message: string) => void
  onDirty: (dirty: boolean) => void
}) {
  const [saved, setSaved] = useState<DecisionConfig>()
  const [requireConfirmation, setRequireConfirmation] = useState(false)
  const [enabled, setEnabled] = useState(false)
  const [url, setUrl] = useState('')
  const [key, setKey] = useState<string>()
  const [model, setModel] = useState('')
  const [headers, setHeaders] = useState<DecisionHeader[]>(DEFAULT_HEADERS)
  const [loading, setLoading] = useState(true)
  const [reload, setReload] = useState(0)
  const [operation, setOperation] = useState<'test' | 'save'>()
  const [testResult, setTestResult] = useState<ConnectionTest>()
  const [detailsOpen, setDetailsOpen] = useState(false)
  const [error, setError] = useState('')
  const headingId = useId()
  const detailsId = useId()

  const normalizedUrl = url.trim().replace(/\/+$/, '')
  const normalizedModel = model.trim()
  const normalizedHeaders = normalizeHeaders(headers)
  const addressChanged = !!saved && normalizedUrl !== saved.url
  const hasEmptyHeaderName = normalizedHeaders.some((entry) => !entry.name)
  const dirty =
    !!saved &&
    (enabled !== saved.enabled ||
      requireConfirmation !== saved.require_confirmation ||
      addressChanged ||
      key !== undefined ||
      normalizedModel !== saved.model ||
      !headersEqual(normalizedHeaders, saved.headers))
  const keyHint = !addressChanged && key === undefined ? saved?.api_key_hint : null
  const testError = testResult?.error ?? testResult?.checks.find((check) => check.error)?.error
  const detailLabel = detailsOpen ? '收起状态详情' : '查看状态详情'
  const StatusIcon = testResult?.healthy ? CircleCheck : CircleX

  useEffect(() => {
    const controller = new AbortController()
    void request<DecisionConfig>('/api/decision/settings', {
      signal: AbortSignal.any([controller.signal, AbortSignal.timeout(10000)]),
    }).then(
      (config) => {
        if (controller.signal.aborted) return
        setSaved(config)
        setEnabled(config.enabled)
        setRequireConfirmation(config.require_confirmation ?? false)
        setUrl(config.url)
        setModel(config.model)
        setHeaders(config.headers.map((entry) => ({ ...entry })))
        setLoading(false)
      },
      (failure) => {
        if (controller.signal.aborted) return
        setError(failure.message)
        setLoading(false)
      },
    )
    return () => controller.abort()
  }, [reload])

  function applyDraft(
    nextUrl: string,
    nextKey: string | undefined,
    nextModel: string,
    nextHeaders: DecisionHeader[],
    nextEnabled = enabled,
    nextRequireConfirmation = requireConfirmation,
  ) {
    setEnabled(nextEnabled)
    setRequireConfirmation(nextRequireConfirmation)
    setUrl(nextUrl)
    setKey(nextKey)
    setModel(nextModel)
    setHeaders(nextHeaders)
    setTestResult(undefined)
    setDetailsOpen(false)
    setError('')
    onDirty(
      !!saved &&
        (nextEnabled !== saved.enabled ||
          nextRequireConfirmation !== saved.require_confirmation ||
          nextUrl.trim().replace(/\/+$/, '') !== saved.url ||
          nextKey !== undefined ||
          nextModel.trim() !== saved.model ||
          !headersEqual(normalizeHeaders(nextHeaders), saved.headers)),
    )
  }

  function updateHeader(index: number, field: 'name' | 'value', nextValue: string) {
    const nextHeaders = headers.map((entry, i) =>
      i === index ? { ...entry, [field]: nextValue } : entry,
    )
    applyDraft(url, key, model, nextHeaders)
  }

  function addHeader() {
    applyDraft(url, key, model, [...headers, { name: '', value: '' }])
  }

  function removeHeader(index: number) {
    applyDraft(
      url,
      key,
      model,
      headers.filter((_, i) => i !== index),
    )
  }

  async function submit(action: 'test' | 'save') {
    setOperation(action)
    if (action === 'test') {
      setTestResult(undefined)
      setDetailsOpen(false)
    }
    setError('')
    const body = JSON.stringify({
      enabled,
      require_confirmation: requireConfirmation,
      url: url.trim(),
      api_key: key,
      model: normalizedModel,
      headers: normalizedHeaders,
    })
    try {
      if (action === 'test') {
        const response = await fetch('/api/decision/test', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body,
          signal: AbortSignal.timeout(30000),
        })
        const result = (await response.json().catch(() => ({}))) as
          ConnectionTest | { error?: string }
        if (!('checks' in result)) {
          throw new Error(result.error || `测试连接失败（HTTP ${response.status}）`)
        }
        setTestResult(result)
      } else {
        const result = await request<DecisionConfig>('/api/decision/settings', {
          method: 'PUT',
          body,
        })
        setSaved(result)
        setEnabled(result.enabled)
        setRequireConfirmation(result.require_confirmation ?? false)
        setUrl(result.url)
        setKey(undefined)
        setModel(result.model)
        setHeaders(result.headers.map((entry) => ({ ...entry })))
        onDirty(false)
        notify('决策配置已保存')
      }
    } catch (failure) {
      const message = (failure as Error).message
      if (action === 'test') setTestResult({ healthy: false, error: message, checks: [] })
      else setError(message)
    } finally {
      setOperation(undefined)
    }
  }

  if (!saved) {
    return loading ? (
      <p role="status">正在读取决策配置…</p>
    ) : (
      <Alert
        severity="error"
        action={
          <Button
            onClick={() => {
              setError('')
              setLoading(true)
              setReload((value) => value + 1)
            }}
          >
            重试
          </Button>
        }
      >
        {error}
      </Alert>
    )
  }

  const canSubmit = !!normalizedUrl && !!normalizedModel && !hasEmptyHeaderName && !operation

  return (
    <section className="memory-provider-settings" aria-labelledby={headingId}>
      <h3 id={headingId}>火山 SystemOne</h3>
      <div className="memory-provider-fields">
        <Row
          label="启用决策"
          description="启用后会向配置的决策 API 发送当前消息、必要的近期对话和成员及任务摘要。关闭后群聊使用基础路由规则。"
        >
          <ButtonBase
            role="switch"
            aria-label="启用决策"
            aria-checked={enabled}
            disabled={!!operation}
            className="setting-switch"
            onClick={() => applyDraft(url, key, model, headers, !enabled)}
          >
            <img src={`/icons/switch-MuiSwitchSmall${enabled ? 'On' : 'Off'}.svg`} alt="" />
          </ButtonBase>
        </Row>
        <Row
          label="写操作需确认"
          description="关闭时直接执行决策判断（如创建并启动任务、停止、重试、改派等）；开启后需在群聊中手动确认。"
        >
          <ButtonBase
            role="switch"
            aria-label="写操作需确认"
            aria-checked={requireConfirmation}
            disabled={!!operation}
            className="setting-switch"
            onClick={() => applyDraft(url, key, model, headers, enabled, !requireConfirmation)}
          >
            <img
              src={`/icons/switch-MuiSwitchSmall${requireConfirmation ? 'On' : 'Off'}.svg`}
              alt=""
            />
          </ButtonBase>
        </Row>
        <Row label="API URL" description="火山方舟 System One API 接口地址。">
          <TextField
            fullWidth
            value={url}
            placeholder="https://ark.cn-beijing.volces.com/api/v1/systemone"
            disabled={!!operation}
            slotProps={{ htmlInput: { 'aria-label': 'API URL', maxLength: 2048 } }}
            onChange={(event) => applyDraft(event.target.value, undefined, model, headers)}
          />
        </Row>
        <Row label="API Key" description="已保存的密钥最多显示末四位。输入新密钥可替换。">
          <TextField
            fullWidth
            type="password"
            autoComplete="new-password"
            value={key ?? ''}
            placeholder={keyHint ?? '输入 API Key'}
            disabled={!!operation}
            slotProps={{
              htmlInput: { 'aria-label': 'API Key', maxLength: 8192 },
              input: {
                endAdornment: keyHint ? (
                  <InputAdornment position="end">
                    <Button
                      size="small"
                      disabled={!!operation}
                      onClick={() => applyDraft(url, '', model, headers)}
                    >
                      清除密钥
                    </Button>
                  </InputAdornment>
                ) : undefined,
              },
            }}
            onChange={(event) => applyDraft(url, event.target.value || undefined, model, headers)}
          />
        </Row>
        <Row label="模型" description="用于决策评估的模型 ID 或推理接入点 ID。">
          <TextField
            fullWidth
            value={model}
            placeholder="doubao-seed-2-1-lite-260915"
            disabled={!!operation}
            error={!normalizedModel}
            helperText={!normalizedModel ? '请填写模型名称。' : undefined}
            slotProps={{ htmlInput: { 'aria-label': '模型', maxLength: 256 } }}
            onChange={(event) => applyDraft(url, key, event.target.value, headers)}
          />
        </Row>
        <div className="decision-headers-block">
          <div className="decision-headers-head">
            <div>
              <label>自定义请求头</label>
              <p>请求火山 SystemOne API 时附带的 HTTP 请求头，默认包含 Beta 标识头。</p>
            </div>
            <Button
              size="small"
              variant="outlined"
              startIcon={<Plus size={14} aria-hidden />}
              disabled={!!operation}
              onClick={addHeader}
            >
              添加请求头
            </Button>
          </div>
          {headers.length > 0 && (
            <div className="decision-headers-list" role="group" aria-label="自定义请求头">
              {headers.map((entry, index) => (
                <div key={index} className="decision-header-row">
                  <TextField
                    size="small"
                    value={entry.name}
                    placeholder="Header 名称"
                    disabled={!!operation}
                    error={!entry.name.trim()}
                    slotProps={{
                      htmlInput: {
                        'aria-label': `请求头名称 ${index + 1}`,
                        maxLength: 256,
                      },
                    }}
                    onChange={(event) => updateHeader(index, 'name', event.target.value)}
                  />
                  <TextField
                    size="small"
                    value={entry.value}
                    placeholder="Header 值"
                    disabled={!!operation}
                    slotProps={{
                      htmlInput: {
                        'aria-label': `请求头值 ${index + 1}`,
                        maxLength: 2048,
                      },
                    }}
                    onChange={(event) => updateHeader(index, 'value', event.target.value)}
                  />
                  <Tooltip title="删除请求头">
                    <span>
                      <IconButton
                        size="small"
                        aria-label={`删除请求头 ${index + 1}`}
                        disabled={!!operation}
                        onClick={() => removeHeader(index)}
                      >
                        <Trash2 size={15} aria-hidden />
                      </IconButton>
                    </span>
                  </Tooltip>
                </div>
              ))}
            </div>
          )}
          {hasEmptyHeaderName && (
            <p className="decision-headers-error" role="alert">
              请填写所有请求头名称，或删除空行。
            </p>
          )}
        </div>
        <section className="openviking-connection-test" aria-label="连接测试">
          <Row label="连接测试" description="向火山 SystemOne API 发送最小判定请求验证连通性。">
            <div className="agent-memory-actions">
              {testResult && (
                <div className="openviking-test-status">
                  <span
                    className="openviking-status"
                    data-healthy={testResult.healthy}
                    role="status"
                  >
                    <StatusIcon aria-hidden size={16} />
                    {testResult.healthy ? '连接正常' : '连接异常'}
                  </span>
                  {!!testResult.checks.length && (
                    <Tooltip title={detailLabel}>
                      <IconButton
                        aria-label={detailLabel}
                        aria-expanded={detailsOpen}
                        aria-controls={detailsId}
                        className="openviking-test-toggle"
                        size="small"
                        onClick={() => setDetailsOpen((open) => !open)}
                      >
                        <ChevronDown size={16} aria-hidden />
                      </IconButton>
                    </Tooltip>
                  )}
                </div>
              )}
              <Button variant="outlined" disabled={!canSubmit} onClick={() => void submit('test')}>
                {operation === 'test' ? '正在测试…' : '测试连接'}
              </Button>
            </div>
          </Row>
          {testError && (
            <Alert severity="error" className="openviking-test-error">
              {testError}
            </Alert>
          )}
          {!!testResult?.checks.length && (
            <section
              id={detailsId}
              className="openviking-test-output"
              aria-label="连接测试输出"
              hidden={!detailsOpen}
            >
              {testResult.checks.map((check) => {
                const CheckIcon = check.error ? CircleX : CircleCheck
                return (
                  <div key={check.request} className="openviking-test-check">
                    <div className="openviking-test-request">
                      <span className="openviking-status" data-healthy={!check.error}>
                        <CheckIcon
                          role="img"
                          aria-label={check.error ? '失败' : '通过'}
                          size={16}
                        />
                      </span>
                      <code>{check.request}</code>
                      {check.http_status !== null && <span>HTTP {check.http_status}</span>}
                    </div>
                    <pre tabIndex={0}>{check.output || check.error || '响应正文为空'}</pre>
                  </div>
                )
              })}
            </section>
          )}
        </section>
        {error && (
          <Alert severity="error" className="openviking-test-error">
            {error}
          </Alert>
        )}
      </div>
      <div className="memory-provider-actions">
        {dirty && (
          <Button
            disabled={!!operation}
            onClick={() =>
              applyDraft(
                saved.url,
                undefined,
                saved.model,
                saved.headers.map((entry) => ({ ...entry })),
                saved.enabled,
                saved.require_confirmation ?? false,
              )
            }
          >
            放弃修改
          </Button>
        )}
        <Button
          variant="contained"
          disabled={!dirty || !canSubmit}
          onClick={() => void submit('save')}
        >
          {operation === 'save' ? '正在保存…' : '保存配置'}
        </Button>
      </div>
    </section>
  )
}
