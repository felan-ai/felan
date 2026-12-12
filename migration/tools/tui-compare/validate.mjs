import assert from 'node:assert/strict';
const name = s => typeof s === 'string' && /^[a-z\d][a-z\d_-]{0,63}$/i.test(s);
const text = s => typeof s === 'string' && s.length > 0 && !s.includes('\0');
const ms = n => Number.isInteger(n) && n > 0 && n <= 300000;
const timestamp = s => typeof s === 'string' && /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z$/.test(s) && Number.isFinite(Date.parse(s));
function isLegacySession(session) {
  if (!session || typeof session !== 'object' || Array.isArray(session)) return false;
  if (Object.hasOwn(session, 'transcript')) return Object.keys(session).length === 1 && name(session.transcript);
  return name(session.id) && text(session.prompt) && (session.title === undefined || text(session.title))
    && (session.timestamp === undefined || timestamp(session.timestamp));
}

export function initialArguments(scenario, resume) {
  if (resume === 'picker') return ['--resume'];
  if (resume) return resume === 'fresh' ? [] : ['--continue'];
  return scenario.initialMessage === undefined ? [] : ['--', scenario.initialMessage];
}

export function launchReady(screen, marker, hasSession) {
  return !hasSession && screen.includes(marker);
}

export function validate(catalog) {
  const ids = new Set();
  for (const { id, steps, provider = [], files = {}, legacy, taskFixture, fixtureCredential, initialMessage, readyBeforeSession, fakeMarkitdown } of catalog) {
    assert(name(id) && !ids.has(id), 'Invalid or duplicate scenario ID');
    ids.add(id);
    assert(Array.isArray(provider) && provider.every(reply => Array.isArray(reply.parts)), 'Expected scripted replies');
    assert(files && !Array.isArray(files) && typeof files === 'object');
    for (const [file, contents] of Object.entries(files)) assert(file.split('/').every(part => /^[\w.-]+$/.test(part) && !['.', '..'].includes(part)) && typeof contents === 'string', 'Invalid fixture file');
    if (legacy !== undefined) {
      const sessions = [legacy].flat();
      assert(sessions.length > 0 && sessions.every(isLegacySession), 'Invalid legacy session');
      assert.equal(new Set(sessions.map(session => session.id ?? session.transcript)).size, sessions.length, 'Duplicate legacy session');
    }
    if (taskFixture !== undefined) assert(taskFixture === true && name(legacy?.id), 'Task fixture needs a fixed legacy session ID');
    assert(fixtureCredential === undefined || fixtureCredential === true, 'Invalid fixture flag');
    assert(initialMessage === undefined || text(initialMessage), 'Invalid initial message');
    assert(readyBeforeSession === undefined || text(readyBeforeSession), 'Invalid pre-session readiness marker');
    assert(readyBeforeSession === undefined || !fixtureCredential, 'Pre-session readiness needs an unsigned-in fixture');
    assert(fakeMarkitdown === undefined || fakeMarkitdown === true, 'Invalid fake MarkItDown flag');
    assert(Array.isArray(steps));
    const checkpoints = new Set();
    for (const step of steps) {
      assert.equal(Object.keys(step).length, 1, 'Expected one action per step');
      const [[kind, value]] = Object.entries(step);
      if (kind === 'checkpoint') {
        assert(name(value) && !checkpoints.has(value), 'Invalid or duplicate checkpoint');
        checkpoints.add(value);
      } else if (kind === 'text' || kind === 'prompt') assert(text(value));
      else if (kind === 'keys') assert(text(value) || (Array.isArray(value) && value.length && value.every(text)), 'Invalid keys');
      else if (kind === 'release') assert(name(value) && provider.some(reply => reply.parts.some(part => part.after === value)), 'Unknown provider gate');
      else if (kind === 'resize') assert(Array.isArray(value) && value.length === 2 && value.every(n => Number.isInteger(n) && n >= 20 && n <= 300));
      else if (kind === 'resume') assert(value === true || value === 'picker' || value === 'fresh', 'Invalid second-client resume mode');
      else if (kind === 'waitForEviction') assert(value === true);
      else if (kind === 'wait') {
        const modes = ['ms', 'text', 'idle', 'settle'].filter(k => Object.hasOwn(value, k));
        assert.equal(modes.length, 1);
        assert(Object.keys(value).every(k => [...modes, 'timeoutMs', 'onTimeout'].includes(k)));
        assert(value.onTimeout === undefined || (modes[0] === 'text' && value.onTimeout === 'observe'));
        if (modes[0] === 'ms') assert((ms(value.ms) || value.ms === 0) && value.timeoutMs === undefined);
        else assert(ms(value.timeoutMs) && (modes[0] === 'text' ? text(value.text) : value[modes[0]] === true));
      } else assert.fail(`Unknown step: ${kind}`);
    }
    assert(checkpoints.size, 'Scenario needs a checkpoint');
  }
  return catalog;
}
