// Export the site into a fresh directory and deploy it with the pinned
// Wrangler. Arguments go to `wrangler deploy`: `--dry-run` checks the
// upload without publishing.
import { execFileSync } from 'node:child_process'
import { join } from 'node:path'

const run = (args, cwd, stdout = 'inherit') =>
  execFileSync(process.execPath, args, { cwd, encoding: 'utf8', stdio: ['ignore', stdout, 'inherit'] })

// export.js prints the directory it wrote as its last line.
const assets = run(['export.js'], join(import.meta.dirname, '../wasm'), 'pipe').trim().split('\n').at(-1)
console.log('Exported ' + assets)
const wrangler = join(import.meta.dirname, 'node_modules/wrangler/bin/wrangler.js')
run([wrangler, 'deploy', '--config', 'wrangler.jsonc', '--assets', assets, ...process.argv.slice(2)],
  import.meta.dirname)
