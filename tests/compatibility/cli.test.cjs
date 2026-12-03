const assert = require('node:assert/strict');
const { spawnSync } = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { test } = require('node:test');

const upstream = process.env.P0_UPSTREAM_DIR && path.resolve(process.env.P0_UPSTREAM_DIR);
assert.ok(upstream, 'Set P0_UPSTREAM_DIR to the isolated upstream archive with npm dependencies installed');
const cli = path.join(upstream, 'ai-reminder.js');
const fixtures = path.resolve(__dirname, '..', 'fixtures');

function isolatedCli(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'notify-p0-cli-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const env = {};
  const allow = /^(path|systemroot|systemdrive|comspec|windir|pathext|temp|tmp|lang)$/i;
  for (const [name, val] of Object.entries(process.env)) {
    if (allow.test(name)) env[name] = val;
  }
  const envFile = path.join(root, 'fixture.env');
  fs.writeFileSync(envFile, '', 'utf8');
  Object.assign(env, {
    USERPROFILE: root, HOME: root, APPDATA: root,
    AI_CLI_COMPLETE_NOTIFY_DATA_DIR: root,
    AI_CLI_COMPLETE_NOTIFY_ENV_PATH: envFile
  });
  return {
    root,
    call(args, input) {
      const result = spawnSync(process.execPath, [cli, ...args], {
        cwd: root, env, encoding: 'utf8', input, timeout: 20_000, windowsHide: true
      });
      assert.ifError(result.error);
      return result;
    }
  };
}

test('CLI-01 paths, unknown command and Hook stdout contracts', (t) => {
  const { root, call } = isolatedCli(t);
  fs.writeFileSync(path.join(root, 'settings.json'), JSON.stringify({
    version: 2,
    channels: Object.fromEntries(['webhook', 'telegram', 'desktop', 'sound', 'email', 'gotify']
      .map(name => [name, { enabled: false }])),
    sources: { grok: { enabled: false }, antigravity: { enabled: false } }
  }));
  const paths = call(['paths']);
  assert.equal(paths.status, 0, paths.stderr);
  assert.equal(paths.stderr, '');
  const dto = JSON.parse(paths.stdout);
  assert.equal(dto.dataDir, root);
  assert.equal(dto.settingsPath, path.join(root, 'settings.json'));
  assert.equal(dto.latestWatchLogPath, '');
  assert.deepEqual(Object.keys(dto), [
    'dataDir', 'envPath', 'settingsPath', 'statePath', 'watchLogsDir',
    'activeWatchLogPath', 'latestWatchLogPath'
  ]);
  const unknown = call(['p0-unknown']);
  assert.equal(unknown.status, 1);
  assert.equal(unknown.stdout, '');
  assert.match(unknown.stderr, /未知命令/);
  for (const [source, args, input, stdout] of [
    ['gemini', [], fs.readFileSync(path.join(fixtures, 'hooks/gemini-after-agent.json'), 'utf8'), '{}'],
    ['codex', [], 'malformed', '{}'],
    ['deepseek', [], '{}', '{}'],
    ['grok', [], '{}', ''],
    ['zcode', [], '{"hook_event_name":"UserPromptSubmit","session_id":"z1"}', ''],
    ['antigravity', ['--antigravity-event', 'stop'], '{}', '{"decision":"allow"}']
  ]) {
    const result = call(['notify', '--source', source, '--from-hook', ...args], input);
    assert.equal(result.status, 0, result.stderr);
    assert.equal(result.stdout.trim(), stdout, source);
  }
});

test('CLI-02 default, legacy, UTF-16 settings, shallow patch, and timer consumption', (t) => {
  const { root, call } = isolatedCli(t);
  const settings = path.join(root, 'settings.json');
  function config() {
    const value = call(['config']);
    assert.equal(value.status, 0, value.stderr);
    return JSON.parse(value.stdout);
  }
  assert.deepEqual(config(), JSON.parse(fs.readFileSync(path.join(fixtures, 'config/settings-defaults.json'), 'utf8')));
  fs.copyFileSync(path.join(fixtures, 'config/legacy.json'), settings);
  const migrated = config();
  assert.equal(migrated.app.name, 'Fixture');
  assert.deepEqual(migrated.channels.webhook.urls, ['https://notify.example.invalid/fixture']);
  assert.deepEqual(
    [migrated.sources.claude.channels.webhook, migrated.sources.claude.channels.telegram, migrated.sources.claude.channels.sound],
    [false, true, false]
  );
  const old = { version: 2, ui: { closeBehavior: 'tray', hideDockIcon: true }, summary: { timeoutMs: 15000 } };
  fs.writeFileSync(settings, Buffer.concat([Buffer.from([0xff, 0xfe]), Buffer.from(JSON.stringify(old), 'utf16le')]));
  assert.equal(config().ui.closeBehavior, 'tray');
  assert.equal(config().summary.timeoutMs, 30000);
  const patched = call(['config', '--set', JSON.stringify({
    ui: { language: 'en' }, sources: { claude: { minDurationMinutes: 60 } }
  })]);
  assert.equal(patched.status, 0, patched.stderr);
  assert.deepEqual([JSON.parse(patched.stdout).ui.closeBehavior, JSON.parse(patched.stdout).ui.hideDockIcon], ['ask', false]);
  const start = call(['start', '--s', 'claude', '--m', 'P0 fixture']);
  assert.equal(start.status, 0, start.stderr);
  assert.match(start.stdout, /已记录开始/);
  const statePath = path.join(root, 'state.json');
  assert.equal(Object.keys(JSON.parse(fs.readFileSync(statePath, 'utf8')).tasks).length, 1);
  const stop = call(['stop']);
  assert.equal(stop.status, 0, stop.stderr);
  assert.match(stop.stdout, /below threshold/);
  assert.deepEqual(JSON.parse(fs.readFileSync(statePath, 'utf8')).tasks, {});
  const secondStop = call(['stop']);
  assert.equal(secondStop.status, 0, secondStop.stderr);
  assert.match(secondStop.stdout, /No duration recorded/);
});
