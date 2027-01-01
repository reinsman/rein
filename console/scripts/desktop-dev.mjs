import { execFileSync, spawn } from 'node:child_process'
import { once } from 'node:events'
import { resolve } from 'node:path'
import { createServer } from 'vite'

const root = resolve(import.meta.dirname, '..')
const cli = resolve(root, '../target/debug/rein')
const status = JSON.parse(execFileSync(cli, ['daemon', 'start', '--json'], { encoding: 'utf8' }))
const backend = new URL(status.console_url)
if (backend.protocol !== 'http:' || !['127.0.0.1', '[::1]'].includes(backend.hostname)) {
  throw new Error('Expected a local reind address')
}
process.env.REIND_URL = backend.origin
// Keep the isolated Vite port even when reind had to choose another port.
const port = process.env.REIND_HTTP_ADDR === '127.0.0.1:8921' ? 5181 : 5180
const server = await createServer({
  root,
  clearScreen: false,
  cacheDir: `node_modules/.vite-desktop-${port}`,
  server: { host: '127.0.0.1', port, strictPort: false, cors: false },
})

try {
  // A repeated launch must reach the desktop single-instance handler even if
  // the first Vite server is still running on the preferred port.
  await server.listen()
  const url = new URL(server.resolvedUrls.local[0]).origin
  console.log(`Rein Dev: ${url} → ${backend.origin} (reind PID ${status.pid})`)
  const app = spawn('tauri', ['dev', '--no-watch'], {
    cwd: resolve(root, '../desktop'),
    stdio: 'inherit',
    env: { ...process.env, REIN_DEV_URL: url },
  })
  const [code, signal] = await once(app, 'exit')
  process.exitCode = code ?? (signal === 'SIGINT' ? 130 : 1)
} finally {
  await server.close()
}
