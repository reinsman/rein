import { useEffect, useId, useState } from 'react'
import { Alert, Button, IconButton, InputAdornment, TextField, Tooltip } from '@mui/material'
import { ChevronDown, CircleCheck, CircleX } from 'lucide-react'
import { request } from '../services/localService'
import { Row } from './Settings'

type Connection = { url: string; api_key_hint: string | null; score_threshold: number }
type ConnectionTest = {
  healthy: boolean
  error?: string
  checks: { request: string; http_status: number | null; output: string; error: string | null }[]
}

function thresholdText(score: number) {
  const rounded = score.toFixed(2)
  return Number(rounded) === score ? rounded : String(score)
}

export function OpenVikingSettings({
  notify,
  onDirty,
}: {
  notify: (message: string) => void
  onDirty: (dirty: boolean) => void
}) {
  const [saved, setSaved] = useState<Connection>()
  const [url, setUrl] = useState('')
  const [key, setKey] = useState<string>()
  const [scoreInput, setScoreInput] = useState('')
  const [loading, setLoading] = useState(true)
  const [reload, setReload] = useState(0)
  const [operation, setOperation] = useState<'test' | 'save'>()
  const [testResult, setTestResult] = useState<ConnectionTest>()
  const [detailsOpen, setDetailsOpen] = useState(false)
  const [error, setError] = useState('')
  const headingId = useId()
  const detailsId = useId()
  const addressChanged = url.trim().replace(/\/+$/, '') !== saved?.url
  const score = Number(scoreInput)
  const validScore = scoreInput !== '' && score >= 0 && score <= 1
  const dirty =
    addressChanged || key !== undefined || !validScore || score !== saved?.score_threshold
  const keyHint = !addressChanged && key === undefined ? saved?.api_key_hint : null
  const testError = testResult?.error ?? testResult?.checks.find((check) => check.error)?.error
  const detailLabel = detailsOpen ? '收起状态详情' : '查看状态详情'
  const StatusIcon = testResult?.healthy ? CircleCheck : CircleX

  useEffect(() => {
    const controller = new AbortController()
    void request<Connection>('/api/openviking/settings', {
      signal: AbortSignal.any([controller.signal, AbortSignal.timeout(10000)]),
    }).then(
      (config) => {
        if (controller.signal.aborted) return
        setSaved(config)
        setUrl(config.url)
        setScoreInput(thresholdText(config.score_threshold))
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

  function update(nextUrl: string, nextKey: string | undefined, nextScore = scoreInput) {
    setUrl(nextUrl)
    setKey(nextKey)
    setScoreInput(nextScore)
    setTestResult(undefined)
    setDetailsOpen(false)
    setError('')
    onDirty(
      nextUrl.trim().replace(/\/+$/, '') !== saved?.url ||
        nextKey !== undefined ||
        nextScore === '' ||
        Number(nextScore) !== saved?.score_threshold,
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
      url: url.trim(),
      api_key: key,
      score_threshold: action === 'save' ? score : undefined,
    })
    try {
      if (action === 'test') {
        const response = await fetch('/api/openviking/health', {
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
        const result = await request<Connection>('/api/openviking/settings', {
          method: 'PUT',
          body,
        })
        setSaved(result)
        setUrl(result.url)
        setKey(undefined)
        setScoreInput(thresholdText(result.score_threshold))
        onDirty(false)
        notify('OpenViking 配置已保存')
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
      <p role="status">正在读取 OpenViking 配置…</p>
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

  return (
    <section className="memory-provider-settings" aria-labelledby={headingId}>
      <h3 id={headingId}>OpenViking</h3>
      <div className="memory-provider-fields">
        <Row label="API URL" description="OpenViking 服务的 HTTP 或 HTTPS 地址。">
          <TextField
            fullWidth
            value={url}
            placeholder="https://…"
            disabled={!!operation}
            slotProps={{ htmlInput: { 'aria-label': 'API URL', maxLength: 2048 } }}
            onChange={(event) => update(event.target.value, undefined)}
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
                    <Button size="small" disabled={!!operation} onClick={() => update(url, '')}>
                      清除密钥
                    </Button>
                  </InputAdornment>
                ) : undefined,
              },
            }}
            onChange={(event) => update(url, event.target.value || undefined)}
          />
        </Row>
        <Row label="相关性阈值" description="只返回达到此相关性分数的搜索结果。范围 0 到 1。">
          <TextField
            fullWidth
            type="number"
            value={scoreInput}
            disabled={!!operation}
            error={!validScore}
            helperText={!validScore ? '请输入 0 到 1 之间的数值。' : undefined}
            slotProps={{
              htmlInput: {
                'aria-label': '相关性阈值',
                min: 0,
                max: 1,
                step: 'any',
                inputMode: 'decimal',
              },
            }}
            onChange={(event) => update(url, key, event.target.value)}
          />
        </Row>
        <section className="openviking-connection-test" aria-label="连接测试">
          <Row label="连接测试" description="通过 OpenViking API 检查服务状态和访问权限。">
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
              <Button
                variant="outlined"
                disabled={!url.trim() || !!operation}
                onClick={() => void submit('test')}
              >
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
            onClick={() => update(saved.url, undefined, thresholdText(saved.score_threshold))}
          >
            放弃修改
          </Button>
        )}
        <Button
          variant="contained"
          disabled={!dirty || !url.trim() || !validScore || !!operation}
          onClick={() => void submit('save')}
        >
          {operation === 'save' ? '正在保存…' : '保存配置'}
        </Button>
      </div>
    </section>
  )
}
