import assert from 'node:assert/strict';
import { recording, until, user, withCliFixture } from './legacy-cli-fixture.mjs';

await withCliFixture(async ({ dir, activate, configure }) => {
  const keys = ['ANTHROPIC_API_KEY', 'ANTHROPIC_AUTH_TOKEN', 'ANTHROPIC_BASE_URL'];
  for (const key of keys) process.env[key] = `test-${key}`;
  process.env.FELAN_BRIDGE_TEST_ENV = 'preserved';
  process.env.CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC = 'daemon-value';
  const environment = { ...process.env };
  const cases = [];
  const scenarios = [
    ...['Invalid API key', 'Please run /login', 'not logged in', 'authentication_error', 'OAuth token has expired', 'Invalid bearer token']
      .map(result => ({ frame: { type: 'result', subtype: 'success', is_error: true, result } })),
    { startupError: 'Invalid API key' }, { exitError: 'Invalid bearer token' },
    { frame: { type: 'result', subtype: 'error_during_execution', errors: ['overloaded'] } },
    { frame: { type: 'result', subtype: 'error_during_execution', error: { message: 'not logged in' } } },
    { frame: { type: 'result', subtype: 'error_during_execution', result: 'not logged in' } },
    { frame: { type: 'result', subtype: 'success', result: 'Please run /login' } },
  ];
  for (const inherit of [false, true]) {
    const { provider, model, hooks } = activate({ inheritAnthropicEnvironment: inherit, autoMemoryEnabled: inherit });
    for (const live of [false, true]) {
      for (const scenario of scenarios) {
        const { trace } = await configure(`auth-${cases.length}`, {
          mode: 'auth', ...scenario, messages: [scenario.frame].filter(Boolean),
        });
        const sessionId = `auth-${cases.length}`;
        const session = { cwd: dir, sessionManager: { getSessionId: () => sessionId }, ui: { notify() {} } };
        if (live) await hooks.session_start({ reason: 'new' }, session);
        const context = { messages: [user('Check provider result.')] };
        const stream = provider.streamSimple(model(), context, { reasoning: 'high', ...(live && { sessionId }) });
        const events = [];
        for await (const { type } of stream) events.push(type);
        const { stopReason, errorMessage, content } = await stream.result();
        if (live) await hooks.session_shutdown({}, session);
        const [{ env, autoMemory, args }] = await until(async () => {
          const rows = await trace();
          return rows.some(row => row.closed) && rows;
        }, sessionId);
        for (const key of keys) assert.equal(env[key], inherit ? environment[key] : undefined);
        assert.equal(env.FELAN_BRIDGE_TEST_ENV, 'preserved');
        assert.equal(env.DISABLE_AUTO_COMPACT, '1');
        assert.equal(env.ENABLE_CLAUDEAI_MCP_SERVERS, '0');
        assert.equal(env.CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC, '1');
        assert.equal(autoMemory, inherit && live);
        assert.equal(args.includes('--no-session-persistence'), !live);
        cases.push({ inherit, live, scenario, env, autoMemory, stopReason, errorMessage, content, events });
      }
    }
  }
  const { CC_RECORDER_CASE, ...after } = process.env;
  assert.deepEqual(after, environment);
  await recording('auth', cases);
});
