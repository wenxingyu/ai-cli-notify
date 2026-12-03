// ai-cli-complete-notify:deepseek-plugin:v1
import { spawn } from 'node:child_process';
const createRuntime = function createDeepseekRuntime({ send, getCwd, getGoal } = {}) {
  const sessions = new WeakMap();
  const pending = new Set();
  let disposed = false;

  function textOf(content) {
    return Array.isArray(content)
      ? content.filter((block) => block?.type === 'text' && typeof block.text === 'string').map((block) => block.text).join('')
      : '';
  }

  function onEvent(session, event) {
    if (disposed || !session || typeof session !== 'object' || !event || session.header?.origin === 'subagent') return;
    let state = sessions.get(session);
    if (!state) {
      state = { turn: null, queuedPrompt: '', queuedUser: false, queuedBackground: false };
      sessions.set(session, state);
    }
    const data = event.data || {};
    if (event.type === 'turn/start') {
      if (!Number.isInteger(data.turn) || data.turn < 1 || !Number.isFinite(event.time)) return;
      if (state.turn?.id === data.turn) return;
      state.turn = {
        id: data.turn,
        startedAt: event.time,
        prompt: state.queuedPrompt,
        hasUser: state.queuedUser,
        background: state.queuedBackground,
        assistant: '',
        ended: false,
      };
      state.queuedPrompt = '';
      state.queuedUser = false;
      state.queuedBackground = false;
      return;
    }
    if (event.type === 'user/message') {
      const kind = data.source?.kind;
      if (kind !== 'user' && kind !== 'goal' && kind !== 'schedule') return;
      const turn = state.turn && !state.turn.ended ? state.turn : null;
      if (kind === 'user') {
        const prompt = textOf(data.content);
        if (turn) {
          turn.hasUser = true;
          turn.prompt = [turn.prompt, prompt].filter(Boolean).join('\n\n');
        } else {
          state.queuedUser = true;
          state.queuedPrompt = [state.queuedPrompt, prompt].filter(Boolean).join('\n\n');
        }
      } else if (turn) turn.background = true;
      else state.queuedBackground = true;
      return;
    }
    const turn = state.turn;
    if (!turn || turn.ended || data.turn !== turn.id) return;
    if (event.type === 'assistant/message') {
      turn.assistant = textOf(data.message?.content);
      return;
    }
    if (event.type !== 'turn/end') return;
    turn.ended = true;
    if (data.reason?.kind !== 'completed' || !turn.hasUser || turn.background || !Number.isFinite(event.time)) return;
    let cwd = session.header?.cwd || '';
    try {
      cwd = getCwd?.(session) || cwd;
      const goal = getGoal?.(session);
      if (goal && ['active', 'paused'].includes(goal.phase)) return;
    } catch (_error) {
      return;
    }
    const payload = {
      hook_event_name: 'TurnEnd',
      session_id: String(session.id || session.header?.id || ''),
      turn_id: turn.id,
      cwd: String(cwd),
      started_at: turn.startedAt,
      completed_at: event.time,
      user_prompt: turn.prompt,
      last_assistant_message: turn.assistant,
      reason: 'completed',
    };
    if (!payload.session_id || payload.completed_at < payload.started_at) return;
    // Session observers must return immediately; failures never escape into the agent loop.
    const job = Promise.resolve().then(() => disposed ? false : send?.(payload)).catch(() => false);
    pending.add(job);
    void job.finally(() => pending.delete(job));
  }

  return {
    onEvent,
    onDispose(session) { sessions.delete(session); },
    async drain() { await Promise.allSettled([...pending]); },
    async dispose() {
      disposed = true;
      await Promise.allSettled([...pending]);
    },
  };
};
const createTransport = function createDeepseekTransport({ command, args, spawnProcess, env, timeoutMs = 120000 }) {
  const running = new Map();
  let disposed = false;
  return {
    send(payload) {
      if (disposed) return Promise.resolve(false);
      return new Promise((resolve) => {
        let child;
        let timer;
        let settled = false;
        const finish = (ok) => {
          if (settled) return;
          settled = true;
          clearTimeout(timer);
          if (child) running.delete(child);
          resolve(ok);
        };
        try {
          child = spawnProcess(command, args, {
            stdio: ['pipe', 'ignore', 'ignore'],
            windowsHide: true,
            env,
          });
          running.set(child, finish);
          child.on('error', () => finish(false));
          child.on('close', (code) => finish(code === 0));
          child.stdin.on('error', () => {
            finish(false);
            try { child.kill('SIGKILL'); } catch (_error) { /* Already exited. */ }
          });
          timer = setTimeout(() => {
            try { child.kill('SIGKILL'); } catch (_error) { /* Already exited. */ }
            finish(false);
          }, timeoutMs);
          timer.unref?.();
          child.stdin.end(JSON.stringify(payload));
        } catch (_error) {
          try { child?.kill('SIGKILL'); } catch (_killError) { /* Already exited. */ }
          finish(false);
        }
      });
    },
    dispose() {
      disposed = true;
      for (const [child, finish] of running) {
        try { child.kill('SIGKILL'); } catch (_error) { /* Already exited. */ }
        finish(false);
      }
    },
  };
};
export const name = 'ai-cli-complete-notify-deepseek-plugin';
export const inject = ['workingDirectory'];
export function apply(ctx) {
  const transport = createTransport({
    ...__NOTIFY_COMMAND__,
    spawnProcess: spawn,
    env: { ...process.env, AI_CLI_COMPLETE_NOTIFY_DESKTOP_STDOUT: '0' },
  });
  const runtime = createRuntime({
    send: (payload) => transport.send(payload),
    getCwd: (session) => ctx.workingDirectory.get(session),
    getGoal: (session) => {
      const agent = ctx.get('agents')?.get(session.id);
      return agent ? ctx.get('goals')?.get(agent) : undefined;
    },
  });
  ctx.on('session/event', runtime.onEvent);
  ctx.on('session/disposed', runtime.onDispose);
  ctx.effect(() => () => {
    transport.dispose();
    return runtime.dispose();
  });
}
