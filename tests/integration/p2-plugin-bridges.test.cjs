const assert = require('node:assert/strict');
const { spawnSync } = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { pathToFileURL } = require('node:url');
const { test } = require('node:test');
const { setTimeout: delay } = require('node:timers/promises');

const executable = process.env.P2_NOTIFY_HOOK;
assert.ok(executable && path.isAbsolute(executable), 'Set P2_NOTIFY_HOOK to the built native executable');

function install(t, source) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'p2-host-'));
  const home = path.join(root, '路径 with spaces');
  const data = path.join(root, 'data');
  const opencode = path.join(home, 'opencode');
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  fs.mkdirSync(home);
  fs.mkdirSync(data);
  fs.writeFileSync(path.join(data, 'settings.json'), JSON.stringify({
    sources: { deepseek: { enabled: true } }
  }));
  const installed = spawnSync(executable, [
    'hooks', 'install', '--target', source, '--data-dir', data, '--json'
  ], {
    cwd: home, encoding: 'utf8', timeout: 10000,
    env: { ...process.env, HOME: home, USERPROFILE: home, OPENCODE_CONFIG_DIR: opencode }
  });
  assert.ifError(installed.error);
  assert.equal(installed.status, 0, installed.stderr);
  const settingsPath = JSON.parse(installed.stdout).settingsPath;
  return { home, data, settingsPath };
}

function inbox(data) {
  const directory = path.join(data, 'source-inbox');
  if (!fs.existsSync(directory)) return [];
  return fs.readdirSync(directory).filter(name => name.endsWith('.json'))
    .map(name => JSON.parse(fs.readFileSync(path.join(directory, name), 'utf8')).event);
}

test('OpenCode ESM forwards idle and error through the installed native argv', async (t) => {
  const { home, data, settingsPath } = install(t, 'opencode');
  const modulePath = path.join(home, 'opencode-host.mjs');
  fs.copyFileSync(settingsPath, modulePath);
  const original = globalThis.Bun;
  t.after(() => { globalThis.Bun = original; });
  const argv = [];
  globalThis.Bun = {
    spawn({ cmd, stdin, cwd }) {
      argv.push(cmd);
      const output = spawnSync(cmd[0], cmd.slice(1), { cwd, input: stdin, encoding: 'utf8', timeout: 10000 });
      assert.equal(output.status, 0, output.stderr);
    }
  };
  const { AiCliCompleteNotifyPlugin } = await import(pathToFileURL(modulePath));
  const plugin = await AiCliCompleteNotifyPlugin({
    client: { session: { messages: async () => [{
      info: { role: 'assistant' }, parts: [{ type: 'text', text: 'Visible OpenCode reply' }]
    }] } },
    directory: home
  });
  await plugin.event({ event: { type: 'session.status', properties: { sessionID: 'native-host', status: { type: 'busy' } } } });
  assert.equal(argv.length, 0);
  const idle = { type: 'session.status', properties: { sessionID: 'native-host', status: { type: 'idle' } } };
  await plugin.event({ event: idle });
  await plugin.event({ event: idle });
  await plugin.event({ event: { type: 'session.error', properties: { sessionID: 'native-host', error: { message: 'Host fixture failed' } } } });
  assert.equal(argv.length, 2);
  assert.equal(argv.every(args => path.normalize(args[0]) === path.normalize(executable)), true);
  assert.deepEqual(inbox(data).map(event => event.kind).sort(), ['completed', 'failed']);
});

test('DeepSeek ESM observer invokes the native binary for a committed user turn', async (t) => {
  const { home, data, settingsPath } = install(t, 'deepseek');
  const { apply } = await import(pathToFileURL(settingsPath));
  const callbacks = new Map();
  let dispose = () => {};
  apply({
    workingDirectory: { get: () => home },
    get: () => undefined,
    on(name, handler) { callbacks.set(name, handler); },
    effect(effect) { dispose = effect(); }
  });
  t.after(() => dispose());
  const send = callbacks.get('session/event');
  const session = { id: 'native-harness', header: { cwd: home } };
  const record = (type, data, time) => send(session, { type, time, data });
  record('turn/start', { turn: 1 }, 1000);
  record('user/message', { source: { kind: 'user' }, content: [{ type: 'text', text: 'Fixture question' }] }, 1100);
  record('assistant/message', { turn: 1, message: { content: [{ type: 'text', text: 'Visible DeepSeek reply' }] } }, 2000);
  record('turn/end', { turn: 1, reason: { kind: 'completed' } }, 2100);
  record('turn/end', { turn: 1, reason: { kind: 'completed' } }, 2200);
  const deadline = Date.now() + 7000;
  while (Date.now() < deadline && inbox(data).length === 0) await delay(50);
  const events = inbox(data);
  assert.equal(events.length, 1);
  assert.equal(events[0].origin, 'plugin');
  assert.equal(events[0].output, 'Visible DeepSeek reply');
  assert.equal(events[0].durationMs, 1100);
});
