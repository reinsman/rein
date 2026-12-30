import { existsSync, mkdtempSync, mkdirSync, writeFileSync, rmSync } from 'node:fs'
import { createServer } from 'node:http'
import { once } from 'node:events'
import { tmpdir } from 'node:os'
import { resolve, dirname } from 'node:path'
import { fileURLToPath } from 'node:url'
import { spawn } from 'node:child_process'

const root = resolve(dirname(fileURLToPath(import.meta.url)), '../..')
const home = mkdtempSync(`${tmpdir()}/rein-console-test-`)
mkdirSync(`${home}/agents`)
mkdirSync(`${home}/openviking`)
writeFileSync(`${home}/openviking/client.json`, 'invalid legacy configuration')
writeFileSync(`${home}/openviking/memory-client.json`, 'invalid legacy configuration')
const apiKey = 'memory-test-key-1234'
const memoryDirectory = 'viking://user/default/peers/memory-agent/memories'
const shortcutsUri = `${memoryDirectory}/preferences/editor/shortcuts.md`
const guideUri = `${memoryDirectory}/preferences/editor/guide.md`
const unsyncedUri = `${memoryDirectory}/experiences/context-search.md`
const overviewUri = `${memoryDirectory}/preferences/.overview.md`
const files = new Map([
  [shortcutsUri, '保留编辑器快捷键。'],
  [guideUri, '# 编辑器指南\n\n- 确认键位\n- 记录常用命令'],
  [unsyncedUri, '尚未同步的远程完整正文。'],
  [overviewUri, '目录的完整摘要。'],
])
const fields = '\n\n<!-- MEMORY_FIELDS\n{"memory_type":"preferences"}\n-->'
const staleRawReads = new Map()
const sessions = new Map()
async function readJson(request) {
  const chunks = []
  for await (const chunk of request) chunks.push(chunk)
  return JSON.parse(Buffer.concat(chunks).toString())
}
const openViking = createServer(async (request, response) => {
  const { pathname, searchParams } = new URL(request.url, 'http://127.0.0.1')
  const send = (status, body) => {
    response.writeHead(status, { 'Content-Type': 'application/json' })
    response.end(JSON.stringify(body))
  }
  if (request.method === 'GET' && pathname === '/openviking/health') {
    return send(200, { status: 'ok', healthy: true })
  }
  if (request.headers['x-api-key'] !== apiKey) {
    return send(401, {
      status: 'error',
      error: { code: 'UNAUTHENTICATED', message: `Rejected key: ${request.headers['x-api-key']}` },
    })
  }
  const sessionsPath = '/openviking/api/v1/sessions'
  if (pathname === sessionsPath && request.method === 'GET') {
    return send(200, { status: 'ok', result: [...sessions.values()] })
  }
  if (pathname === sessionsPath && request.method === 'POST') {
    const { session_id, auto_commit_policy, memory_policy } = await readJson(request)
    if (!/^[A-Za-z0-9-]+$/.test(session_id))
      return send(400, { status: 'error', error: { code: 'INVALID_ARGUMENT' } })
    if (sessions.has(session_id)) return send(409, { status: 'error' })
    const session = {
      session_id,
      uri: `viking://user/default/sessions/${session_id}`,
      auto_commit_policy,
      memory_policy,
      messages: [],
      attempts: [],
    }
    sessions.set(session_id, session)
    return send(200, { status: 'ok', result: session })
  }
  const deletion = pathname.match(/^\/openviking\/api\/v1\/sessions\/([^/]+)$/)
  if (deletion && request.method === 'GET') {
    const session = sessions.get(decodeURIComponent(deletion[1]))
    return session
      ? send(200, { status: 'ok', result: session })
      : send(404, { status: 'error', error: { code: 'NOT_FOUND' } })
  }
  if (deletion && request.method === 'DELETE') {
    const session_id = decodeURIComponent(deletion[1])
    const session = sessions.get(session_id)
    if (!session) return send(404, { status: 'error', error: { code: 'NOT_FOUND' } })
    if (session.messages.some(({ content }) => content === '远程删除失败'))
      return send(503, { status: 'error' })
    sessions.delete(session_id)
    return send(200, { status: 'ok', result: { session_id } })
  }
  const batch = pathname.match(/^\/openviking\/api\/v1\/sessions\/([^/]+)\/messages\/batch$/)
  if (batch && request.method === 'POST') {
    const session = sessions.get(decodeURIComponent(batch[1]))
    if (!session) return send(404, { status: 'error' })
    const { messages } = await readJson(request)
    session.attempts.push(messages[0].content)
    if (messages[0].content === '模拟记忆上传失败') return send(503, { status: 'error' })
    session.messages.push(...messages)
    return send(200, { status: 'ok', result: { added: messages.length } })
  }
  const uri = searchParams.get('uri')
  if (request.method === 'POST' && pathname === '/openviking/api/v1/search/search') {
    const body = await readJson(request)
    const filter = body.filter
    if (
      body.mode !== 'context' ||
      body.context_type !== 'memory' ||
      body.peer_scope !== 'actor' ||
      typeof body.score_threshold !== 'number' ||
      body.score_threshold < 0 ||
      body.score_threshold > 1 ||
      'target_uri' in body ||
      request.headers['x-openviking-actor-peer'] !== 'memory-agent' ||
      filter?.field !== 'uri' ||
      filter?.op !== 'must' ||
      filter?.para !== '-d=-1' ||
      filter?.conds?.length !== 1 ||
      filter?.conds?.[0] !== memoryDirectory
    ) {
      return send(400, { status: 'error' })
    }
    if (body.query === '检索失败') {
      return send(200, {
        status: 'ok',
        result: { entries: [], stats: { retrieval_errors: [{ domain: 'memory' }] } },
      })
    }
    if (body.query === '代码审查输出偏好') {
      return send(200, {
        status: 'ok',
        result: {
          entries: [
            {
              uri: `${memoryDirectory}/preferences/chat.md`,
              text: '代码审查按影响从高到低排列。',
              score: 0.94,
            },
            { uri: `${memoryDirectory}/preferences/weak.md`, text: '低相关性片段', score: 0.72 },
            { uri: `${memoryDirectory}/preferences/unknown.md`, text: '未评分片段' },
            { uri: `${memoryDirectory}-other/preferences/chat.md`, text: '目录外片段', score: 1 },
          ],
        },
      })
    }
    const entries =
      body.query === '编辑器'
        ? [
            {
              uri: shortcutsUri,
              category: 'preferences',
              text: '# 编辑器快捷键\n保留常用编辑设置。',
              score: 0.87,
            },
            {
              uri: unsyncedUri,
              category: 'experiences',
              text: '# 编辑器搜索经验\n在远程找到相关笔记。',
              score: 0.42,
            },
            { uri: overviewUri, category: 'preferences', text: '# 偏好概览' },
            { uri: `${memoryDirectory}/folder.md`, text: '# 名称以 .md 结尾的目录' },
            { uri: `${memoryDirectory}/preferences/data.json`, text: '# JSON 记录' },
            { uri: `${memoryDirectory}-other/private.md`, text: '# 目录外记录' },
            {
              uri: 'viking://user/default/peers/memory-agent-other/memories/private.md',
              text: '# 其他 Agent 的记录',
            },
          ]
            .filter(({ uri }) => ![shortcutsUri, unsyncedUri].includes(uri) || files.has(uri))
            .filter(({ score }) => score === undefined || score >= body.score_threshold)
        : []
    return send(200, { status: 'ok', result: { entries, stats: {} } })
  }
  if (request.method === 'GET' && pathname === '/openviking/api/v1/fs/stat') {
    if (request.headers['x-openviking-actor-peer'] !== 'memory-agent') {
      return send(403, { status: 'error' })
    }
    if (uri === 'viking://~/peers/memory-agent/memories') {
      return send(200, { status: 'ok', result: { uri: memoryDirectory, isDir: true } })
    }
    if (uri === `${memoryDirectory}/folder.md`) {
      return send(200, { status: 'ok', result: { uri, isDir: true } })
    }
    if (files.has(uri)) {
      return send(200, { status: 'ok', result: { uri, isDir: false } })
    }
  }
  if (request.method === 'GET' && pathname === '/openviking/api/v1/fs/ls') {
    if (uri === 'viking://') {
      return send(200, {
        status: 'ok',
        result: [],
        trace: `Key used: ${request.headers['x-api-key']}`,
      })
    }
    if (uri === memoryDirectory && searchParams.get('recursive') === 'true') {
      const first = searchParams.get('offset') === '0'
      const result = first
        ? ['preferences', 'preferences/editor', 'folder.md'].map((path) => ({
            uri: `${memoryDirectory}/${path}`,
            isDir: true,
          }))
        : [
            ...[shortcutsUri, guideUri].filter((uri) => files.has(uri)),
            `${memoryDirectory}/preferences/data.json`,
          ].map((uri) => ({ uri, isDir: false }))
      return send(200, { status: 'ok', result, has_more: first })
    }
  }
  if (request.method === 'GET' && pathname === '/openviking/api/v1/content/read') {
    if (files.has(uri)) {
      const raw = searchParams.get('raw') === 'true'
      const stale = raw ? staleRawReads.get(uri) : undefined
      const content = stale?.content ?? files.get(uri)
      if (stale && --stale.remaining === 0) staleRawReads.delete(uri)
      return send(200, {
        status: 'ok',
        result: raw ? content + fields : content,
      })
    }
  }
  if (request.method === 'POST' && pathname === '/openviking/api/v1/content/write') {
    const body = await readJson(request)
    if (
      request.headers['x-openviking-actor-peer'] !== 'memory-agent' ||
      ![shortcutsUri, unsyncedUri].includes(body.uri) ||
      !files.has(body.uri) ||
      typeof body.content !== 'string' ||
      body.content.includes('MEMORY_FIELDS') ||
      body.mode !== 'replace' ||
      body.wait !== true
    ) {
      return send(400, { status: 'error' })
    }
    const contentUpdated = body.content !== '模拟未落盘'
    if (contentUpdated) {
      if (body.uri === shortcutsUri) {
        staleRawReads.set(body.uri, {
          content: files.get(body.uri),
          remaining: body.content === '远程已写入，但回读延迟。' ? 5 : 1,
        })
      }
      files.set(body.uri, body.content)
    }
    return send(200, {
      status: 'ok',
      result: {
        uri: body.uri,
        content_updated: contentUpdated,
        vector_status: body.uri === unsyncedUri ? 'queued' : 'complete',
      },
    })
  }
  if (request.method === 'DELETE' && pathname === '/openviking/api/v1/fs') {
    if (
      request.headers['x-openviking-actor-peer'] !== 'memory-agent' ||
      ![shortcutsUri, unsyncedUri].includes(uri) ||
      searchParams.get('recursive') !== 'false'
    ) {
      return send(400, { status: 'error' })
    }
    files.delete(uri)
    return send(200, { status: 'ok', result: { uri } })
  }
  return send(404, { status: 'error', error: { code: 'NOT_FOUND' } })
})
openViking.listen(0, '127.0.0.1')
await once(openViking, 'listening')
const connectionFile = `${home}/ov-connection.json`
writeFileSync(
  connectionFile,
  JSON.stringify({
    url: `http://127.0.0.1:${openViking.address().port}/openviking`,
    api_key: apiKey,
  }),
  { mode: 0o600 },
)
for (const provider of ['pi', 'codex']) {
  mkdirSync(`${home}/${provider}`)
  writeFileSync(
    `${home}/agents/${provider}.json`,
    JSON.stringify({
      name: provider,
      provider,
      enabled: true,
      directory: `${home}/${provider}`,
      command: resolve(root, 'target/debug/examples/fake-acp-agent'),
      permissions: 'workspace_write',
      env_passthrough: ['REIN_FAKE_CONSOLE', 'REIN_FAKE_TRACE'],
    }),
  )
}
let stopping = false
let restarting = false
function start() {
  const child = spawn(resolve(root, 'target/debug/reind'), {
    env: {
      ...process.env,
      HOME: home,
      REIND_HOME: home,
      REIND_HTTP_ADDR: '127.0.0.1:18920',
      OPENVIKING_CLI_CONFIG_FILE: connectionFile,
      REIN_FAKE_CONSOLE: '1',
      REIN_FAKE_TRACE: `${home}/agent-trace.jsonl`,
    },
    stdio: 'inherit',
  })
  child.on('exit', (code) => {
    if (restarting && !stopping) {
      restarting = false
      daemon = start()
      return
    }
    openViking.close()
    rmSync(home, { recursive: true, force: true })
    process.exit(code ?? 0)
  })
  return child
}
let daemon = start()
function stop() {
  if (!stopping) {
    stopping = true
    daemon.kill('SIGTERM')
  }
}
process.on('SIGTERM', stop)
process.on('SIGINT', stop)
// Only the test harness can request a restart, using its private temporary directory.
const restart = `${home}/restart-test-daemon`
const watch = setInterval(() => {
  if (stopping || restarting || !existsSync(restart)) return
  rmSync(restart)
  restarting = true
  daemon.kill('SIGTERM')
}, 100)
watch.unref()
