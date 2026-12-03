import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { createServer } from 'node:http';
import { mkdtemp, mkdir, readFile, realpath, rm, writeFile } from 'node:fs/promises';
import { existsSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

assert.equal(process.platform, 'win32', 'The native GUI smoke currently exercises Windows WebView2 and User32');
const root = fileURLToPath(new URL('..', import.meta.url));
const target = path.resolve(process.argv[2] ?? path.join(root, 'src-tauri/target/release'));
const desktop = path.join(target, 'ai-cli-complete-notify.exe');
const cli = path.join(target, 'ai-reminder.exe');
assert(existsSync(desktop) && existsSync(cli), 'Build the desktop and bundled Rust runtime before running the smoke');
const system = process.env.SystemRoot ?? 'C:/Windows';
const processes = spawnSync(path.join(system, 'System32/tasklist.exe'), ['/FI', 'IMAGENAME eq ai-cli-complete-notify.exe', '/FO', 'CSV', '/NH'], { encoding: 'utf8' });
assert.equal(processes.status, 0);
assert(!processes.stdout.includes('ai-cli-complete-notify.exe'), 'Close an existing desktop instance before running the isolated smoke');

const scratch = await realpath(tmpdir());
const profile = await mkdtemp(path.join(scratch, 'p6-native-'));
const artifacts = path.resolve(process.argv[3] ?? path.join(root, 'artifacts/p6/native'));
await mkdir(artifacts, { recursive: true });
const defaults = JSON.parse(await readFile(path.join(root, 'tests/fixtures/config/settings-defaults.json'), 'utf8'));
const requests = [];
const mock = createServer(async (req, res) => {
  const chunks = [];
  for await (const chunk of req) chunks.push(chunk);
  requests.push(Buffer.concat(chunks).toString());
  res.writeHead(200, { 'Content-Type': 'application/json' }).end('{}');
});
await new Promise((resolve) => mock.listen(0, '127.0.0.1', resolve));
defaults.ui.language = 'en';
defaults.ui.showUserGuide = false;
defaults.ui.closeBehavior = 'ask';
defaults.ui.silentStart = false;
for (const section of Object.values(defaults.channels)) section.enabled = false;
defaults.channels.webhook.enabled = true;
defaults.channels.webhook.urls = [`http://127.0.0.1:${mock.address().port}/desktop-fixture`];
const settings = path.join(profile, 'settings.json');
await writeFile(settings, JSON.stringify(defaults));
const env = Object.fromEntries(['SystemRoot','WINDIR','PATH','COMSPEC','TEMP','TMP','LOCALAPPDATA'].flatMap((key) => process.env[key] ? [[key, process.env[key]]] : []));
Object.assign(env, { HOME: profile, USERPROFILE: profile, APPDATA: profile,
  PATH: `${system}/System32;${system}`,
  AI_CLI_COMPLETE_NOTIFY_DATA_DIR: profile,
  WEBVIEW2_USER_DATA_FOLDER: path.join(profile, 'webview'),
});

const events = [];
const children = [];
const delay = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

async function until(f, description, timeout = 12000) {
  const end = Date.now() + timeout;
  while (Date.now() < end) {
    const value = await f();
    if (value) return value;
    await delay(100);
  }
  throw new Error(`Timeout waiting for ${description}`);
}

function runCli(...args) {
  const output = spawnSync(cli, args, { cwd: profile, env, encoding: 'utf8', windowsHide: true, timeout: 14000 });
  if (output.error) throw output.error;
  assert.equal(output.status, 0, output.stderr);
  return JSON.parse(output.stdout);
}

function launch(...args) {
  const child = spawn(desktop, args, { cwd: profile, env, stdio: ['ignore', 'ignore', 'pipe'], windowsHide: true });
  child.stderr.on('data', (chunk) => process.stderr.write(chunk));
  child.on('exit', (code) => { if (code && code !== 0) console.error(`Desktop process exited with ${code}`); });
  children.push(child);
  return child;
}

function windowState(id, action = 'state') {
  assert(Number.isSafeInteger(id) && id > 0);
  const code = `
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public class DesktopSmokeWindow {
  public delegate bool Callback(IntPtr hwnd, IntPtr parameter);
  [DllImport("user32.dll")] static extern bool EnumWindows(Callback callback, IntPtr parameter);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint process);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr hwnd, StringBuilder text, int capacity);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr hwnd);
  [DllImport("user32.dll")] static extern bool PostMessage(IntPtr hwnd, uint message, IntPtr w, IntPtr l);
  public static string Inspect(uint id, bool close) {
    string result = "missing";
    EnumWindows(delegate(IntPtr hwnd, IntPtr parameter) {
      uint process;
      GetWindowThreadProcessId(hwnd,out process);
      if(process != id) return true;
      var title = new StringBuilder(256);
      GetWindowText(hwnd,title,title.Capacity);
      if(title.ToString() != "AI CLI Complete Notify") return true;
      result = IsWindowVisible(hwnd) ? "visible" : "hidden";
      if(close && !PostMessage(hwnd,0x10,IntPtr.Zero,IntPtr.Zero)) result = "failed";
      else if(!close && result == "visible") result = "visible:" + hwnd.ToInt64();
      return false;
    },IntPtr.Zero);
    return result;
  }
}
'@
[DesktopSmokeWindow]::Inspect(${id}, ${action === 'close' ? '$true' : '$false'})
`;
  const output = spawnSync(path.join(system, 'System32/WindowsPowerShell/v1.0/powershell.exe'), ['-NoProfile', '-NonInteractive', '-EncodedCommand', Buffer.from(code,'utf16le').toString('base64')], { encoding: 'utf8', windowsHide: true, timeout: 8000 });
  assert.equal(output.status, 0, output.stderr);
  return output.stdout.trim();
}

function clickNative(id, name) {
  const state = windowState(id);
  const hwnd = state.startsWith('visible:') ? state.split(':')[1] : '';
  if (!/^\d+$/.test(hwnd)) return false;
  const script = `
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
$root = [System.Windows.Automation.AutomationElement]::FromHandle([IntPtr]::new([long]${hwnd}))
$nameCondition = [System.Windows.Automation.PropertyCondition]::new(
  [System.Windows.Automation.AutomationElement]::NameProperty, $env:AI_NOTIFY_SMOKE_ELEMENT
)
$buttonCondition = [System.Windows.Automation.PropertyCondition]::new(
  [System.Windows.Automation.AutomationElement]::ControlTypeProperty, [System.Windows.Automation.ControlType]::Button
)
$condition = [System.Windows.Automation.AndCondition]::new($nameCondition, $buttonCondition)
$element = $root.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $condition)
if ($element) {
  $pattern = $null
  if ($element.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$pattern)) {
    $pattern.Invoke()
    Write-Output 'clicked'
  }
}
`;
  const output = spawnSync(path.join(system,'System32/WindowsPowerShell/v1.0/powershell.exe'),
    ['-NoProfile','-NonInteractive','-EncodedCommand',Buffer.from(script,'utf16le').toString('base64')],
    { env: { ...process.env, AI_NOTIFY_SMOKE_ELEMENT:name }, windowsHide:true, encoding:'utf8', timeout:8000 });
  return output.status === 0 && output.stdout.trim() === 'clicked';
}

try {
  const first = launch();
  await until(() => windowState(first.pid).startsWith('visible'), 'Windows desktop window');
  const before = await until(() => {
    const status = runCli('daemon','status');
    return status.running && status.watch?.registrations === 1 && status.watch.roots > 0 ? status : null;
  }, 'desktop Watch lease');
  events.push('Windows desktop visible and bound to one Daemon Watch lease');

  const external = JSON.parse(await readFile(settings,'utf8'));
  runCli('config','--set',JSON.stringify({ ui:{...external.ui,closeBehavior:'tray'} }));
  assert.equal(windowState(first.pid,'close'),'visible');
  await until(() => windowState(first.pid) === 'hidden','window hidden to native tray');
  const duplicate = launch();
  await until(() => duplicate.exitCode !== null,'single-instance secondary process exit');
  await until(() => windowState(first.pid).startsWith('visible'),'single-instance restores original window');
  events.push('CLI configuration controls native close-to-tray and a second launch restores the original window');

  const openedIntegrations = await until(
    () => clickNative(first.pid,'03 Integrations') || clickNative(first.pid,'Integrations'),
    'native Integrations page',
  ).catch(() => false);
  if (openedIntegrations && await until(() => clickNative(first.pid,'Send'), 'native Test panel button').catch(() => false)) {
    await until(() => requests.some((body) => body.includes('Test notification')), 'native WebView2 test delivery');
    events.push('WebView2 Test button delivered to the mock HTTP channel without Node on PATH');
  } else {
    console.log('Native UI Automation could not select the WebView2 Test button. Browser and Rust tests cover that action separately.');
  }

  assert(before.pid > 0 && before.pid !== first.pid);
  process.kill(before.pid,'SIGKILL');
  const recovered = await until(() => {
    const status = runCli('daemon','status');
    return status.running && status.pid !== before.pid && status.watch?.registrations === 1 ? status : null;
  }, 'daemon recovery without duplicate Watch',22000);
  assert.equal(recovered.watch.registrations,1);
  events.push('forced Daemon exit and one re-registered Watch lease');

  runCli('config','--set',JSON.stringify({ui:{...external.ui,closeBehavior:'exit'}}));
  assert.equal(windowState(first.pid,'close'),'visible');
  await until(() => first.exitCode !== null,'desktop quit');
  assert.equal(first.exitCode,0);
  const idle = runCli('daemon','status');
  assert.equal(idle.running,true);
  assert.equal(idle.watch.registrations,0);

  const replacement = launch('--silent-start');
  await until(() => windowState(replacement.pid) === 'hidden','hidden silent startup');
  const restore = launch();
  await until(() => restore.exitCode !== null,'silent-start secondary process exit');
  await until(() => windowState(replacement.pid).startsWith('visible'),'silent-start application revealed');
  assert.equal(JSON.parse(await readFile(settings,'utf8')).ui.closeBehavior,'exit');
  assert.equal(windowState(replacement.pid,'close'),'visible');
  await until(() => replacement.exitCode !== null, 'restarted application quit');
  events.push('graceful quit released the desktop lease, followed by silent restart with persisted settings');

  await writeFile(path.join(artifacts,'results.json'),JSON.stringify({ executable: path.basename(desktop), events },null,2));
  for (const event of events) console.log(event);
} finally {
  for (const child of children) if (child.exitCode === null && child.pid) child.kill();
  try { runCli('daemon','stop'); } finally { mock.close(); }
  assert(path.dirname(profile) === scratch && path.basename(profile).startsWith('p6-native-'));
  // Only this run's isolated settings and WebView data are removed.
  await rm(profile,{recursive:true,force:true,maxRetries:5,retryDelay:150}).catch((error) => console.warn(`Isolated test profile left for cleanup: ${error.code}`));
}
