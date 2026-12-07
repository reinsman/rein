import { mkdtempSync, mkdirSync, writeFileSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { delimiter, resolve, dirname } from 'node:path'
import { fileURLToPath } from 'node:url'
import { spawn } from 'node:child_process'

const root = resolve(dirname(fileURLToPath(import.meta.url)), '../..')
const home = mkdtempSync(`${tmpdir()}/rein-console-test-`)
mkdirSync(`${home}/agents`)
mkdirSync(`${home}/native`)
mkdirSync(`${home}/bin`)
writeFileSync(`${home}/ovcli.conf`, '{}')
writeFileSync(
  `${home}/bin/ov`,
  `#!/bin/sh
case "$*" in
  "--version") echo "openviking test" ;;
  "health -o json") echo '{"ok":true,"result":{"healthy":true}}' ;;
  "ls viking://user/default/peers/memory-agent/memories "*"--offset 0 -o json")
    echo 'cmd: ov ls test fixture'
    echo '{"ok":true,"has_more":true,"result":[{"uri":"viking://user/default/peers/memory-agent/memories/preferences","isDir":true},{"uri":"viking://user/default/peers/memory-agent/memories/preferences/editor","isDir":true}]}' ;;
  "ls viking://user/default/peers/memory-agent/memories "*"--offset 2 -o json")
    echo '{"ok":true,"has_more":false,"result":[{"uri":"viking://user/default/peers/memory-agent/memories/preferences/editor/shortcuts.md","isDir":false}]}' ;;
  "read viking://user/default/peers/memory-agent/memories/preferences/editor/shortcuts.md -o json")
    echo '{"ok":true,"result":"保留编辑器快捷键。"}' ;;
  *) echo '{"ok":false,"error":{"code":"NOT_FOUND"}}'; exit 1 ;;
esac
`,
  { mode: 0o700 },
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
      native_config: `${home}/native`,
      executable: resolve(root, 'tests/fixtures/workflow_agent.py'),
    }),
  )
}
const child = spawn(resolve(root, 'target/debug/reind'), {
  env: {
    ...process.env,
    HOME: home,
    REIND_HOME: home,
    REIND_HTTP_ADDR: '127.0.0.1:18920',
    CODEX_HOME: `${home}/native`,
    PI_CODING_AGENT_DIR: `${home}/native`,
    PATH: `${home}/bin${delimiter}${process.env.PATH}`,
    OPENVIKING_CLI_CONFIG_FILE: `${home}/ovcli.conf`,
  },
  stdio: 'inherit',
})
let stopping = false
function stop() {
  if (!stopping) {
    stopping = true
    child.kill('SIGTERM')
  }
}
process.on('SIGTERM', stop)
process.on('SIGINT', stop)
child.on('exit', (code) => {
  rmSync(home, { recursive: true, force: true })
  process.exit(code ?? 0)
})
