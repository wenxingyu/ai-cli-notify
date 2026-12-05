import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { cp, mkdir, mkdtemp, readFile, realpath, rm, writeFile } from 'node:fs/promises';
import { existsSync } from 'node:fs';
import path from 'node:path';
import { tmpdir } from 'node:os';
import { createServer } from 'node:http';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright-core';
import pngjs from 'pngjs';

const { PNG } = pngjs;
const root = fileURLToPath(new URL('..', import.meta.url));
const original = path.resolve(process.argv[2] ?? path.join(root, '../ai-cli-complete-notify'));
const output = path.resolve(process.argv[3] ?? path.join(root, 'artifacts/p6/browser'));
const scratch = await realpath(tmpdir());
const checkout = mkdtemp(path.join(scratch, 'p6-baseline-'));
const projectVersion = JSON.parse(await readFile(path.join(root, 'package.json'), 'utf8')).version;
const baselineVersion = JSON.parse(await readFile(path.join(original, 'package.json'), 'utf8')).version;
const defaults = JSON.parse(await readFile(path.join(root, 'tests/fixtures/config/settings-defaults.json'), 'utf8'));
const chrome = [process.env.CHROME_BIN, 'C:/Program Files/Google/Chrome/Application/chrome.exe',
  'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe', '/usr/bin/google-chrome', '/usr/bin/chromium',
  '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'].find((candidate) => candidate && existsSync(candidate));
assert(chrome, 'Set CHROME_BIN to Chromium or Chrome');
const baseline = await checkout;
const candidateBundle = path.join(baseline, 'candidate-dist');
const upstream = capture('git', ['rev-parse', 'HEAD'], original).trim();
const chapters = ['guide', 'notifications', 'sources', 'integrations', 'third-party', 'summary', 'system', 'about-project'];
const mime = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.png': 'image/png', '.svg': 'image/svg+xml', '.jpg': 'image/jpeg' };

function capture(program, args, cwd) {
  const out = spawnSync(program, args, { cwd, encoding: 'utf8' });
  if (out.status !== 0) throw new Error(out.stderr || String(out.error));
  return out.stdout;
}

function runNode(script, args, cwd) {
  return new Promise((resolve, reject) => {
    const child = spawn(process.execPath, [script, ...args], { cwd, stdio: 'inherit' });
    child.once('error', reject);
    child.once('exit', (code) => code === 0 ? resolve() : reject(new Error(`${path.basename(script)} exited ${code}`)));
  });
}

async function buildOriginal() {
  for (const name of ['src-ui', 'desktop/assets/tray.png', 'package.json', 'package-lock.json', 'index.html',
    'vite.config.ts', 'tailwind.config.js', 'postcss.config.js', 'tsconfig.json']) {
    await mkdir(path.dirname(path.join(baseline, name)), { recursive: true });
    await cp(path.join(original, name), path.join(baseline, name), { recursive: true });
  }
  const npm = process.env.npm_execpath;
  assert(npm, 'Run this tool through npm run test:desktop-ui');
  await runNode(npm, ['ci', '--ignore-scripts', '--no-audit', '--no-fund'], baseline);
  await runNode(path.join(baseline, 'node_modules/vite/bin/vite.js'), ['build'], baseline);
  await runNode(path.join(root, 'node_modules/vite/bin/vite.js'), ['build', '--outDir', candidateBundle], root);
}

async function host(folder) {
  const server = createServer(async (req, res) => {
    try {
      const name = new URL(req.url, 'http://localhost').pathname;
      const file = path.resolve(folder, `.${name === '/' ? '/index.html' : name}`);
      assert(file.startsWith(`${folder}${path.sep}`));
      const body = await readFile(file);
      res.setHeader('Content-Type', mime[path.extname(file)] ?? 'application/octet-stream');
      res.end(body);
    } catch {
      res.writeHead(404).end();
    }
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  return { server, url: `http://127.0.0.1:${server.address().port}` };
}

function fixture({ initial, scenario }) {
  const asRecord = (value) => value && typeof value === 'object' && !Array.isArray(value);
  function merge(base, patch) {
    for (const [key, value] of Object.entries(patch)) {
      base[key] = asRecord(base[key]) && asRecord(value) ? merge(base[key], value) : value;
    }
    return base;
  }
  let config = structuredClone(initial);
  config.ui.language = scenario.lang;
  if (scenario.expanded) {
    config.summary.enabled = true;
    config.summary.apiUrl = 'https://example.invalid/v1';
    config.summary.apiKey = 'fixture-secret';
    config.summary.model = 'fixture-model';
    config.ui.autoFocusOnNotify = true;
    config.channels.sound.useCustom = true;
  }
  const paths = { ok: true, status: 'loaded', dataDir: 'C:/Fixture/Profile', envPath: 'C:/Fixture/Profile/.env',
    loadedEnvPath: 'C:/Fixture/Profile/.env', envExists: true, examplePath: '', exampleExists: false, exampleCreated: false, error: '' };
  const hooks = Object.fromEntries(['claude', 'codex', 'gemini', 'opencode', 'zcode', 'grok', 'antigravity', 'deepseek']
    .map((id) => [id, { installed: true, settingsPath: `C:/Fixture/${id}.json` }]));
  hooks.zcode.hooksEnabled = true;
  Object.assign(hooks.deepseek, { requiresManualInstall: true, pluginDir: 'C:/Fixture/DeepSeek',
    installCommand: 'dsh plugin install C:/Fixture/DeepSeek', removeCommand: 'dsh plugin remove notify',
    desktop: { available: false, registered: null, activation: 'unknown' } });
  const herdr = { available: true, configured: true, installed: true, enabled: true,
    dependencies: { bash: true, python3: true } };
  let revision = 1;
  let running = false;
  let failures = scenario.failure ? 1 : 0;
  const calls = [];
  const upcoming = {};
  const callbacks = new Map();
  const events = new Map();
  const loading = scenario.loading ? new Promise(() => {}) : Promise.resolve();
  let handlerId = 0;
  const now = new Date(2026, 3, 12, 9, 30, 42, 0).valueOf();
  const NativeDate = Date;
  window.Date = class extends NativeDate {
    constructor(...args) { super(...(args.length ? args : [now])); }
    static now() { return now; }
  };
  const snapshot = () => ({ revision: String(revision), config: structuredClone(config) });
  const patch = (value) => { config = merge(config, value); revision++; return snapshot(); };
  const emit = (event, payload) => {
    for (const id of events.get(event) ?? []) callbacks.get(id)?.({ event, id, payload });
  };
  const shellResult = (result) => ({ stdout: typeof result === 'string' ? result : JSON.stringify(result), stderr: '', code: 0 });
  const startup = { autostartEnabled: false, autostartSupported: true, silentStartRequested: false, autostartError: null };
  const summary = { ok: true, summary: 'Fixture summary', notification: { results: [{ ok: true, channel: 'webhook' }] } };
  const preview = '{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"ai-reminder notify"}]}]}}';
  const applyWatch = (flag) => { running = flag; return { running, daemonReachable: true, lines: [`[watch] ${flag ? 'started' : 'stopped'}`] }; };
  async function invoke(command, args = {}) {
    calls.push({ command, args });
    if (upcoming[command]) await upcoming[command];
    if (command === 'plugin:event|listen') {
      if (!events.has(args.event)) events.set(args.event, new Set());
      events.get(args.event).add(args.handler);
      return args.handler;
    }
    if (command === 'plugin:event|unlisten') return events.get(args.event)?.delete(args.eventId);
    if (command.startsWith('plugin:window|')) return null;
    if (command === 'get_startup_status') return startup;
    if (command === 'set_autostart_enabled') { startup.autostartEnabled = args.enabled; return args.enabled; }
    if (command.startsWith('plugin:dialog|')) return command.endsWith('|ask');
    if (command.startsWith('plugin:notification|')) return true;
    if (command === 'plugin:shell|spawn') { applyWatch(true); return 10; }
    if (command === 'plugin:shell|kill') { applyWatch(false); return null; }
    if (command === 'plugin:shell|execute') {
      const list = args.args ?? [];
      switch (list[0]) {
        case 'config':
          await loading;
          if (failures) { failures--; throw new Error('Fixture runtime unavailable'); }
          return shellResult(list[1] === '--set' ? patch(JSON.parse(list[2])).config : config);
        case 'env-status': return shellResult(paths);
        case 'hooks':
          if (list[1] === 'preview') return shellResult(preview);
          if (list[1] === 'status') return shellResult(list.includes('herdr') ? { herdr } : hooks);
          return shellResult({ ok: true });
        case 'notify': return shellResult('OK webhook');
        case 'summary-test': return shellResult(summary);
        case 'telegram-check': return shellResult({ ok: true });
        case 'open-watch-log': return shellResult({ ok: true, logReady: true });
        default: return shellResult({ ok: true });
      }
    }
    switch (command) {
      case 'desktop_config_read':
        await loading;
        if (failures) { failures--; throw { code: 'UNAVAILABLE', message: 'Fixture runtime unavailable', retryable: true }; }
        return snapshot();
      case 'desktop_config_patch':
        if (args.request.revision !== String(revision)) return { status: 'conflict', ...snapshot() };
        return { status: 'saved', ...patch(args.request.patch) };
      case 'desktop_env_status': return paths;
      case 'desktop_hook_status': return args.source === 'herdr' ? { herdr } : hooks;
      case 'desktop_hook_preview': return preview;
      case 'desktop_hook_action':
        if (hooks[args.source]) hooks[args.source].installed = args.action !== 'uninstall';
        return { ok: true, output: 'Fixture Hook success' };
      case 'desktop_watch_start': return applyWatch(true);
      case 'desktop_watch_stop': return applyWatch(false);
      case 'desktop_notification_test': return { output: 'OK webhook', nativeDesktop: null };
      case 'desktop_summary_test': return [summary, null];
      case 'desktop_telegram_check': return { ok: true };
      case 'desktop_open': return { logReady: true };
      default: return null;
    }
  }
  window.__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: 'main' }, currentWebview: { label: 'main', windowLabel: 'main' } },
    invoke,
    transformCallback(callback, once) {
      const id = ++handlerId;
      callbacks.set(id, (...args) => { if (once) callbacks.delete(id); callback?.(...args); });
      return id;
    },
    unregisterCallback: (id) => callbacks.delete(id),
  };
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener: (_event, id) => callbacks.delete(id) };
  window.__desktopFixture = { calls, emit, snapshot, patch, upcoming, watch: (flag) => { running = flag; } };
  localStorage.setItem('ai-notify-theme', scenario.theme);
}

function compare(first, second) {
  const original = PNG.sync.read(first);
  const current = PNG.sync.read(second);
  assert.equal(original.width, current.width);
  assert.equal(original.height, current.height);
  const difference = new PNG({ width: original.width, height: original.height });
  let changed = 0;
  for (let offset = 0; offset < original.data.length; offset += 4) {
    const shift = Math.max(...[0, 1, 2].map((n) => Math.abs(original.data[offset + n] - current.data[offset + n])));
    if (shift) changed++;
    difference.data[offset] = shift ? 255 : Math.round(original.data[offset] / 4);
    difference.data[offset + 1] = shift ? 50 : Math.round(original.data[offset + 1] / 4);
    difference.data[offset + 2] = shift ? 80 : Math.round(original.data[offset + 2] / 4);
    difference.data[offset + 3] = 255;
  }
  return { original, current, difference, changed, percent: changed * 100 / (original.width * original.height) };
}

function contactSheet({ original, current, difference }) {
  const sheet = new PNG({ width: original.width * 3, height: original.height });
  [original, current, difference].forEach((image, index) => {
    PNG.bitblt(image, sheet, 0, 0, image.width, image.height, image.width * index, 0);
  });
  return PNG.sync.write(sheet);
}

async function browserState(browser, url, scenario) {
  const context = await browser.newContext({ viewport: { width: scenario.width, height: scenario.height },
    deviceScaleFactor: 1, locale: scenario.lang, colorScheme: scenario.theme === 'system' ? 'dark' : scenario.theme });
  await context.addInitScript(fixture, { initial: defaults, scenario });
  for (const [repository, version] of [
    ['ZekerTop/ai-cli-complete-notify', baselineVersion],
    ['wenxingyu/ai-cli-notify', projectVersion],
  ]) {
    const tag = `v${version}`;
    await context.route(`https://api.github.com/repos/${repository}/releases/latest`, (route) => route.fulfill({
      json: { tag_name: tag, html_url: `https://github.com/${repository}/releases/tag/${tag}` },
    }));
  }
  const page = await context.newPage();
  const errors = [];
  page.on('pageerror', (error) => errors.push(error.message));
  await page.goto(url);
  return { context, page, errors };
}

function navigate(page, key) {
  if (key === 'guide') return page.locator('nav button.nav-guide').click();
  const marker = String(chapters.indexOf(key)).padStart(2, '0');
  return page.locator('nav button.nav-item').filter({ has: page.locator('.nav-marker', { hasText: marker }) }).click();
}

async function measure(page) {
  return page.evaluate(() => {
    const summary = (element) => {
      const rect = element.getBoundingClientRect();
      const style = getComputedStyle(element);
      return { x: rect.x, y: rect.y, width: rect.width, height: rect.height, font: style.font, color: style.color,
        gap: style.gap, padding: style.padding, background: style.backgroundColor, overflowY: style.overflowY,
        scrollWidth: element.scrollWidth, scrollHeight: element.scrollHeight };
    };
    return [...document.querySelectorAll('.sidebar-shell, .content-shell, .content-inner, .panel-card, main h2')].map(summary);
  });
}

async function stateScreens(browser, base, candidate) {
  const scenario = { width: 1280, height: 860, lang: 'zh-CN', theme: 'dark', failure: true };
  const loadingFrames = await Promise.all([base, candidate].map((url) => browserState(browser, url, { ...scenario, loading: true })));
  for (const { page } of loadingFrames) await page.locator('#root').getByText('Loading...', { exact: true }).waitFor();
  const loading = compare(...await Promise.all(loadingFrames.map(({ page }) => page.screenshot({ animations: 'disabled' }))));
  await writeFile(path.join(output, 'loading.png'), contactSheet(loading));
  for (const frame of loadingFrames) { assert.deepEqual(frame.errors, []); await frame.context.close(); }
  const frames = await Promise.all([base, candidate].map((url) => browserState(browser, url, scenario)));
  for (const { page } of frames) await page.getByRole('button', { name: /^(Retry|重试)$/ }).waitFor();
  const failure = compare(...await Promise.all(frames.map(({ page }) => page.screenshot({ animations: 'disabled' }))));
  for (const { page } of frames) {
    await page.getByRole('button', { name: /^(Retry|重试)$/ }).click();
    await page.locator('#quick-start-title').waitFor();
    await page.evaluate(() => window.__desktopFixture.emit('app-close-requested', null));
    await page.getByRole('dialog').waitFor();
  }
  const close = compare(...await Promise.all(frames.map(({ page }) => page.screenshot({ animations: 'disabled' }))));
  for (const frame of frames) { assert.deepEqual(frame.errors, []); await frame.context.close(); }
  await writeFile(path.join(output, 'initialization-error.png'), contactSheet(failure));
  await writeFile(path.join(output, 'close-dialog.png'), contactSheet(close));
  return { loading: loading.percent, failure: failure.percent, close: close.percent };
}

async function behavior(browser, url) {
  const { context, page, errors } = await browserState(browser, url, { width: 1280, height: 860, lang: 'en', theme: 'dark', expanded: true });
  const actions = [];
  await page.locator('#quick-start-title').waitFor();
  await page.waitForFunction(() => window.__desktopFixture.calls.some(({ command }) => command === 'desktop_watch_start'));
  await navigate(page, 'integrations');
  await page.locator('.sidebar-shell label.switch').first().click();
  await page.waitForFunction(() => window.__desktopFixture.calls.some(({ command }) => command === 'desktop_watch_stop'));
  await page.evaluate(() => window.__desktopFixture.emit('desktop-watch-status', { running: false, daemonReachable: false, lines: ['[watch] Daemon unavailable'] }));
  await page.getByText('Daemon unavailable', { exact: false }).waitFor();
  await page.evaluate(() => window.__desktopFixture.emit('desktop-watch-status', { running: true, daemonReachable: true, lines: ['[watch] recovered'] }));
  await page.getByText('[watch] recovered', { exact: false }).waitFor();
  actions.push('watch stopped, unavailable and recovered via desktop event');
  await page.locator('#notification-test').scrollIntoViewIfNeeded();
  await page.getByRole('button', { name: 'Send', exact: true }).click();
  await page.getByText('OK webhook', { exact: true }).waitFor();
  actions.push('typed notification test result');
  await page.locator('nav').getByRole('button').first().focus();
  assert.equal(await page.locator('nav').evaluate((nav) => nav.contains(document.activeElement)), true);
  actions.push('keyboard focus in sidebar');
  await navigate(page, 'system');
  await page.locator('.sidebar-shell select').selectOption('zh-CN');
  await page.waitForFunction(() => window.__desktopFixture.snapshot().config.ui.language === 'zh-CN');
  await page.evaluate(() => {
    const next = window.__desktopFixture.patch({ ui: { language: 'en' }, sources: { claude: { minDurationMinutes: 5 } } });
    window.__desktopFixture.emit('desktop-config-changed', next.revision);
  });
  await page.waitForFunction(() => document.querySelector('.sidebar-shell select')?.value === 'en');
  actions.push('config patch and external revision event sync');
  await page.locator('.theme-selector').getByRole('button', { name: 'Light', exact: true }).click();
  await page.waitForFunction(() => document.documentElement.dataset.theme === 'light');
  await page.locator('.theme-selector').getByRole('button', { name: 'System', exact: true }).click();
  await page.waitForFunction(() => document.documentElement.dataset.theme === 'dark');
  actions.push('light and system theme');
  await navigate(page, 'about-project');
  await page.locator('main').getByRole('heading', { name: 'AI CLI Notify', exact: true }).waitFor();
  await page.getByText('You are using the latest public version.').waitFor();
  await page.getByRole('button', { name: 'Open project repo' }).click();
  await page.waitForFunction(() => window.__desktopFixture.calls.some(({ command, args }) =>
    command === 'desktop_open' && args.target.url === 'https://github.com/wenxingyu/ai-cli-notify'));
  actions.push('current project branding, repository link and release check');
  assert.deepEqual(errors, []);
  await context.close();
  return actions;
}

await mkdir(output, { recursive: true });
let hosted = [];
let browser;
try {
  await buildOriginal();
  hosted = await Promise.all([host(path.join(baseline, 'dist-ui')), host(candidateBundle)]);
  browser = await chromium.launch({ executablePath: chrome, headless: true });
  const comparisons = [];
  for (const scenario of [
    { name: 'desktop-dark-en', width: 1280, height: 860, lang: 'en', theme: 'dark' },
    { name: 'minimum-light-zh', width: 1040, height: 720, lang: 'zh-CN', theme: 'light', expanded: true },
  ]) {
    const frames = await Promise.all(hosted.map(({ url }) => browserState(browser, url, scenario)));
    for (const { page } of frames) await page.locator('#quick-start-title').waitFor();
    for (const key of chapters) {
      for (const { page } of frames) {
        if (key !== 'guide') await navigate(page, key);
        await page.evaluate(() => document.fonts.ready);
        if (key === 'integrations') await page.locator('main pre').first().waitFor({ state: 'attached' });
      }
      const [old, current] = await Promise.all(frames.map(({ page }) => measure(page)));
      const compared = compare(...await Promise.all(frames.map(({ page }) => page.screenshot({ animations: 'disabled' }))));
      const file = `${scenario.name}-${key}.png`;
      await writeFile(path.join(output, file), contactSheet(compared));
      comparisons.push({ scenario: scenario.name, page: key, file, changedPixels: compared.changed,
        percent: compared.percent, metricsEqual: JSON.stringify(old) === JSON.stringify(current), old, current });
      if (key === 'integrations' || key === 'notifications') {
        for (const { page } of frames) await page.locator('main').evaluate((main) => main.scrollTo({ top: main.scrollHeight, behavior: 'instant' }));
        const [before, after] = await Promise.all(frames.map(({ page }) => measure(page)));
        const scrolled = compare(...await Promise.all(frames.map(({ page }) => page.screenshot({ animations: 'disabled' }))));
        const bottom = `${scenario.name}-${key}-bottom.png`;
        await writeFile(path.join(output, bottom), contactSheet(scrolled));
        comparisons.push({ scenario: scenario.name, page: `${key}-bottom`, file: bottom, changedPixels: scrolled.changed,
          percent: scrolled.percent, metricsEqual: JSON.stringify(before) === JSON.stringify(after), old: before, current: after });
      }
    }
    for (const frame of frames) { assert.deepEqual(frame.errors, []); await frame.context.close(); }
  }
  await writeFile(path.join(output, 'results.json'), JSON.stringify({ upstream, browser: browser.version(), comparisons }, null, 2));
  const states = await stateScreens(browser, hosted[0].url, hosted[1].url);
  const actions = await behavior(browser, hosted[1].url);
  const report = { upstream, browser: browser.version(), comparisons, states, actions };
  await writeFile(path.join(output, 'results.json'), JSON.stringify(report, null, 2));
  for (const row of comparisons) console.log(`${row.scenario}/${row.page}: ${row.percent.toFixed(3)}% pixel delta, styles and geometry ${row.metricsEqual ? 'match' : 'differ'}`);
  console.log(`Browser comparisons saved to ${output}`);
} finally {
  await browser?.close();
  for (const { server } of hosted) server.close();
  // This folder is created by this run and contains only the baseline checkout copy.
  assert(path.dirname(baseline) === scratch && path.basename(baseline).startsWith('p6-baseline-'));
  await rm(baseline, { recursive: true, force: true });
}
