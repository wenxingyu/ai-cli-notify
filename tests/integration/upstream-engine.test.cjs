const assert = require('node:assert/strict');
const fs = require('node:fs');
const http = require('node:http');
const os = require('node:os');
const path = require('node:path');
const { test } = require('node:test');
const { setTimeout: delay } = require('node:timers/promises');

assert.ok(process.env.P0_UPSTREAM_DIR, 'Set P0_UPSTREAM_DIR to the isolated upstream archive');
const upstream = path.resolve(process.env.P0_UPSTREAM_DIR);
const fixtures = path.join(__dirname, '..', 'fixtures');
const root = fs.mkdtempSync(path.join(os.tmpdir(), 'notify-p0-engine-'));
process.once('exit', () => fs.rmSync(root, { recursive: true, force: true }));
// The original watch API takes no home-directory parameter. Redirect only this process.
os.homedir = () => root;
for (const name of Object.keys(process.env)) {
  if (/^(CODEX_|CLAUDE_|AI_CLI_COMPLETE_NOTIFY_|.*WEBHOOK_URLS$|GOTIFY_|SUMMARY_|NOTIFICATION_)/i.test(name)) {
    delete process.env[name];
  }
}
Object.assign(process.env, {
  AI_CLI_COMPLETE_NOTIFY_DATA_DIR: root,
  CODEX_WATCH_BACKEND: 'sessions',
  CODEX_TOKEN_GRACE_MS: '200',
  CODEX_SEED_CATCHUP_MS: '0',
  SUMMARY_ENABLED: 'false'
});
const { startWatch } = require(path.join(upstream, 'src', 'watch.js'));
const { sendNotifications } = require(path.join(upstream, 'src', 'engine.js'));
const { getGeminiHookNotificationContext } = require(path.join(upstream, 'src', 'hook-context.js'));

function records(name, valueOverrides = {}) {
  return fs.readFileSync(path.join(fixtures, name), 'utf8').trim().split(/\r?\n/).map((line) => {
    const record = JSON.parse(line);
    return JSON.stringify({ ...record, timestamp: new Date().toISOString(), cwd: root, ...valueOverrides }) + '\n';
  });
}

function configure(url, channelNames) {
  const channels = {
    webhook: { enabled: channelNames.includes('webhook'), urls: [url + '/webhook'] },
    gotify: { enabled: channelNames.includes('gotify'), url, appToken: 'fixture-token' },
    telegram: { enabled: false },
    sound: { enabled: false },
    desktop: { enabled: false },
    email: { enabled: false }
  };
  const selected = Object.fromEntries(Object.keys(channels).map((name) => [name, channelNames.includes(name)]));
  const sources = Object.fromEntries(['claude', 'codex', 'gemini'].map((name) => [name, { channels: selected }]));
  fs.writeFileSync(path.join(root, 'settings.json'), JSON.stringify({ version: 2, channels, sources }));
}

async function receiver(t, beforeResponse = (_requests, res) => res.end('{}')) {
  const requests = [];
  const server = http.createServer((req, res) => {
    let body = '';
    req.setEncoding('utf8');
    req.on('data', chunk => { body += chunk; });
    req.on('end', () => {
      requests.push({ pathname: new URL(req.url, 'http://localhost').pathname, body: JSON.parse(body) });
      beforeResponse(requests, res);
    });
  });
  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', resolve);
  });
  t.after(() => {
    server.closeAllConnections();
    return new Promise(resolve => server.close(resolve));
  });
  return { url: 'http://127.0.0.1:' + server.address().port, requests };
}

async function until(predicate, message) {
  const deadline = performance.now() + 8000;
  while (!predicate() && performance.now() < deadline) await delay(20);
  assert.ok(predicate(), message);
}

function sessionFile(source, relative) {
  const file = path.join(root, source, relative);
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, '');
  return file;
}

test('W-CLAUDE completion waits across the tool cycle', { timeout: 20_000 }, async (t) => {
  const sink = await receiver(t);
  configure(sink.url, ['webhook']);
  const file = sessionFile('.claude', 'projects/fixture/claude.jsonl');
  const logs = [];
  t.after(startWatch({ sources: 'claude', intervalMs: 500, claudeQuietMs: 600, log: value => logs.push(value) }));
  await until(() => logs.some(line => line.includes('following ')), 'Claude attaches to fixture');
  const lines = records('claude/tool-cycle.jsonl');
  fs.appendFileSync(file, lines.slice(0, 3).join(''));
  await delay(1500);
  assert.equal(sink.requests.length, 0);
  fs.appendFileSync(file, lines[3]);
  await until(() => sink.requests.length === 1, 'Claude delivers after final answer');
  assert.match(JSON.stringify(sink.requests[0].body), /检查完成/);
  await delay(650);
  assert.equal(sink.requests.length, 1);
});

test('W-JSONL follows partial append and reads a file after observed truncation', { timeout: 25_000 }, async (t) => {
  const sink = await receiver(t);
  configure(sink.url, ['webhook']);
  const file = sessionFile('.codex', 'sessions/fixture.jsonl');
  const logs = [];
  t.after(startWatch({ sources: 'codex', intervalMs: 500, log: value => logs.push(value) }));
  t.after(() => fs.rmSync(file, { force: true }));
  await until(() => logs.some(line => line.includes('following ')), 'Codex attaches to fixture');
  const lines = records('codex/completion.jsonl');
  const final = lines.at(-1);
  const split = Math.floor(final.length / 2);
  fs.appendFileSync(file, lines.slice(0, -1).join('') + final.slice(0, split));
  await delay(1250);
  assert.equal(sink.requests.length, 0);
  fs.appendFileSync(file, final.slice(split));
  await until(() => sink.requests.length === 1, 'Codex completes after newline');
  assert.match(JSON.stringify(sink.requests[0].body), /Fixture completion/);
  fs.truncateSync(file, 0);
  await delay(1250);
  fs.appendFileSync(file, records('codex/completion.jsonl').join('')
    .replaceAll('fixture-session', 'second-session')
    .replaceAll('fixture-turn', 'second-turn')
    .replace('Fixture completion', 'After truncation'));
  await until(() => sink.requests.length === 2, 'Codex recovers after the file shrinks');
  assert.match(JSON.stringify(sink.requests[1].body), /After truncation/);
  await delay(650);
  assert.equal(sink.requests.length, 2);
});

test('I-DELIVERY webhook and Gotify dispatch concurrently', { timeout: 12_000 }, async (t) => {
  const plan = JSON.parse(fs.readFileSync(path.join(fixtures, 'delivery/receiver-scenarios.json'), 'utf8'))
    .cases.find(item => item.id === 'I-DELIVERY');
  const pending = [];
  let barrierMet = false;
  const sink = await receiver(t, (requests, response) => {
    pending.push(response);
    if (requests.length === plan.releaseAfter) {
      barrierMet = true;
      for (const waiting of pending) waiting.end('{}');
    }
  });
  configure(sink.url, plan.channels);
  const result = await sendNotifications({
    source: 'codex', taskInfo: 'P0 simultaneous delivery', durationMs: 1000, cwd: root, skipDedupe: true
  });
  assert.equal(barrierMet, true);
  assert.deepEqual(sink.requests.map(request => request.pathname).sort(), ['/message', '/webhook']);
  assert.deepEqual(Object.fromEntries(result.results.map(item => [item.channel, item.ok])), plan.expectedResults);
});

test('W-REATTACH rediscovers an evicted growing session with unchanged mtime', { timeout: 20_000 }, async (t) => {
  const sink = await receiver(t);
  configure(sink.url, ['webhook']);
  const oldTopN = process.env.CODEX_FOLLOW_TOP_N;
  const oldCatchup = process.env.CODEX_SEED_CATCHUP_MS;
  process.env.CODEX_FOLLOW_TOP_N = '1';
  process.env.CODEX_SEED_CATCHUP_MS = '30000';
  t.after(() => {
    if (oldTopN === undefined) delete process.env.CODEX_FOLLOW_TOP_N;
    else process.env.CODEX_FOLLOW_TOP_N = oldTopN;
    process.env.CODEX_SEED_CATCHUP_MS = oldCatchup;
  });
  const file = sessionFile('.codex', 'sessions/reattach-a.jsonl');
  const stale = new Date(Date.now() - 90_000);
  fs.utimesSync(file, stale, stale);
  const following = [];
  t.after(startWatch({ sources: 'codex', intervalMs: 500, log: line => following.push(line) }));
  const timesFollowed = target => following.filter(line => line.includes('following ' + target)).length;
  await until(() => timesFollowed(file) === 1, 'Initial session attaches');
  const newer = sessionFile('.codex', 'sessions/reattach-b.jsonl');
  await until(() => timesFollowed(newer) === 1, 'Newer session displaces the first');
  fs.appendFileSync(file, records('codex/completion.jsonl').join('')
    .replaceAll('fixture-session', 'reattach-session')
    .replaceAll('fixture-turn', 'reattach-turn')
    .replace('Fixture completion', 'Rediscovered completion'));
  fs.utimesSync(file, stale, stale);
  await until(() => timesFollowed(file) === 2, 'Periodic discovery reattaches the growing session');
  await until(() => sink.requests.length === 1, 'Catch-up delivers the newly written completion');
  assert.match(JSON.stringify(sink.requests[0].body), /Rediscovered completion/);
  await delay(650);
  assert.equal(sink.requests.length, 1);
});

test('W-GEMINI AfterAgent context and live Watch share a completion across cwd values', { timeout: 18_000 }, async (t) => {
  const sink = await receiver(t);
  configure(sink.url, ['webhook']);
  const fixture = JSON.parse(fs.readFileSync(path.join(fixtures, 'hooks/gemini-after-agent.json'), 'utf8'));
  const file = sessionFile('.gemini', 'tmp/project/chats/session-fixture.json');
  const user = { type: 'user', timestamp: new Date().toISOString(), content: fixture.prompt };
  fs.writeFileSync(file, JSON.stringify({ messages: [user] }));
  const logs = [];
  t.after(startWatch({ sources: 'gemini', intervalMs: 500, geminiQuietMs: 500, log: line => logs.push(line) }));
  await until(() => logs.some(line => line.includes('following ' + file)), 'Gemini attaches to snapshot');
  const hook = getGeminiHookNotificationContext({ ...fixture, transcript_path: file }, '任务已完成');
  const sent = await sendNotifications({ ...hook, source: 'gemini', cwd: path.join(root, 'different-cwd'), fromHook: true });
  assert.equal(sent.results[0].ok, true);
  fs.writeFileSync(file, JSON.stringify({ messages: [user, {
    type: 'gemini', timestamp: new Date().toISOString(), content: fixture.prompt_response
  }] }));
  await until(() => logs.some(line => line.includes('duplicate notification suppressed')), 'Watch logs the duplicate suppression');
  assert.equal(sink.requests.length, 1);
});
