// Tauri runs this hook before starting Vite or compiling the desktop executable.
import { spawnSync } from 'node:child_process';
import { copyFileSync, mkdirSync, readFileSync, writeFileSync, renameSync } from 'node:fs';
import { gzipSync } from 'node:zlib';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const mode = process.argv[2] ?? 'prepare';
if (!['dev', 'build', 'prepare'].includes(mode)) throw new Error('Expected dev, build or prepare');
function run(cmd, args, capture = false) {
  const p = spawnSync(cmd, args, { cwd: root, stdio: capture ? 'pipe' : 'inherit', encoding: 'utf8' });
  if (p.error) throw p.error;
  if (p.status !== 0) process.exit(p.status ?? 1);
  return p.stdout;
}
const host = /^host: (.+)$/m.exec(run('rustc', ['-vV'], true))[1].trim();
const target = process.env.LOLLIPOP_TARGET || process.env.TAURI_ENV_TARGET_TRIPLE || host;
const release = mode === 'build';
const ext = target.includes('windows') ? '.exe' : '';
const staging = join(root, 'src-tauri', 'binaries');
const payload = join(root, 'src-tauri', 'payload');
mkdirSync(staging, { recursive: true });
mkdirSync(payload, { recursive: true });

run(process.env.PYTHON || (process.platform === 'win32' ? 'python' : 'python3'),
  ['scripts/prepare-sidecars.py', '--target', target]);
if (target.endsWith('-apple-darwin')) {
  run('python3', ['build-support/prepare-sparkle.py', target]);
}
for (const name of ['gpop', 'poprysm', 'ethstaker-deposit']) {
  const source = join(staging, name + '-' + target + ext);
  const out = join(payload, name + '.gz');
  // Pack the verified upstream bytes as data. Packaging/signing the desktop app
  // must not rewrite the Mach-O signature and invalidate the upstream hash.
  writeFileSync(out + '.tmp', gzipSync(readFileSync(source), { level: 1 }));
  renameSync(out + '.tmp', out);
}
const flags = ['build', '--locked', '-p', 'lollipop-node-manager', '--bin', 'lollipop-node-manager'];
if (target !== host) flags.push('--target', target);
if (release) flags.push('--release');
run('cargo', flags);
const targetDir = JSON.parse(run('cargo', ['metadata', '--no-deps', '--format-version', '1'], true)).target_directory;
copyFileSync(join(targetDir, target !== host ? target : '', release ? 'release' : 'debug', 'lollipop-node-manager' + ext),
  join(staging, 'lollipop-node-manager-' + target + ext));
if (mode !== 'prepare') {
  run(process.execPath, [join(root, 'node_modules', 'vite', 'bin', 'vite.js'), ...(release ? ['build'] : ['--host', '127.0.0.1', '--port', '1420', '--strictPort'])]);
}
