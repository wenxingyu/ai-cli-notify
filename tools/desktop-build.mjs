import { spawnSync } from 'node:child_process';
import { chmodSync, copyFileSync, mkdirSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('..', import.meta.url));
const [action, ...rest] = process.argv.slice(2);

function run(program, args, options = {}) {
  const result = spawnSync(program, args, { cwd: root, stdio: 'inherit', ...options });
  if (result.error) throw result.error;
  if (result.status !== 0) process.exit(result.status ?? 1);
  return result.stdout;
}

if (!['runtime', 'dev', 'build', 'portable'].includes(action)) {
  throw new Error('Usage: desktop-build.mjs runtime|dev|build|portable [--target TRIPLE] [Tauri options]');
}
if (action === 'portable' && process.platform !== 'win32') throw new Error('The Windows portable package requires a Windows build host');

const targetArg = rest.find((arg) => arg.startsWith('--target='));
const targetIndex = rest.indexOf('--target');
const explicitTarget = targetArg?.split('=')[1] ?? (targetIndex === -1 ? undefined : rest[targetIndex + 1]);
if (targetIndex !== -1 && !explicitTarget) throw new Error('--target requires a Rust target triple');
const metadata = JSON.parse(run('cargo', ['metadata', '--format-version', '1', '--no-deps', '--locked'], { stdio: ['ignore', 'pipe', 'inherit'], encoding: 'utf8' }));
const host = run('rustc', ['-vV'], { stdio: ['ignore', 'pipe', 'inherit'], encoding: 'utf8' }).match(/^host: (\S+)/m)?.[1];
if (!host) throw new Error('Rust host target could not be detected');
const target = explicitTarget ?? host;
if (!/^[a-z0-9_-]+$/.test(target)) throw new Error('Invalid Rust target triple');
const debug = action === 'dev' || rest.includes('--debug');
const profile = debug ? 'debug' : 'release';
const binaries = path.join(root, 'src-tauri', 'binaries');
mkdirSync(binaries, { recursive: true });

function runtime(triple) {
  const cross = explicitTarget !== undefined;
  run('cargo', ['build', '--locked', '-p', 'notify-cli', '--bin', 'ai-reminder', ...(!debug ? ['--release'] : []), ...(cross ? ['--target', triple] : [])]);
  const extension = triple.includes('-windows-') ? '.exe' : '';
  const input = path.join(metadata.target_directory, ...(cross ? [triple] : []), profile, `ai-reminder${extension}`);
  const output = path.join(binaries, `ai-reminder-${triple}${extension}`);
  copyFileSync(input, output);
  if (!extension) chmodSync(output, 0o755);
  return output;
}

if (target === 'universal-apple-darwin') {
  const intel = runtime('x86_64-apple-darwin');
  const arm = runtime('aarch64-apple-darwin');
  run('lipo', ['-create', intel, arm, '-output', path.join(binaries, 'ai-reminder-universal-apple-darwin')]);
} else {
  runtime(target);
}

if (action !== 'runtime') {
  run(process.execPath, [path.join(root, 'node_modules', '@tauri-apps', 'cli', 'tauri.js'),
    action === 'portable' ? 'build' : action, ...rest, ...(action === 'portable' ? ['--no-bundle'] : [])]);
}

if (action === 'portable') {
  const desktop = JSON.parse(run('cargo', ['metadata', '--manifest-path', 'src-tauri/Cargo.toml',
    '--format-version', '1', '--no-deps', '--locked'], { stdio: ['ignore', 'pipe', 'inherit'], encoding: 'utf8' }));
  const build = path.join(desktop.target_directory, ...(explicitTarget ? [explicitTarget] : []), profile);
  const output = path.join(root, 'artifacts', 'p6', 'portable', target);
  mkdirSync(output, { recursive: true });
  for (const name of ['ai-cli-complete-notify.exe', 'ai-reminder.exe']) {
    copyFileSync(path.join(build, name), path.join(output, name));
  }
  copyFileSync(path.join(root, 'LICENSE'), path.join(output, 'LICENSE'));
  console.log(`Desktop binaries: ${output}`);
}
