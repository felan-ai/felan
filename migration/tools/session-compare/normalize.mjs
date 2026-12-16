import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { isAbsolute, join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { zstdCompressSync } from 'node:zlib';
import { boundedText } from '../../../original/apps/daemon/dist/daemon/projection.js';
import { canonicalRequestPayload } from '../../../original/packages/session-protocol/dist/requests.js';
import { requestRetainUntil, requestTimestamp, UUID_V7_PATTERN } from '../../../original/packages/session-protocol/dist/request-id.js';
import { compactionEstimates, fallbackRequestSizes, normalizePowerlineContext } from './derived-fixture-values.mjs';

const rules = JSON.parse(readFileSync(new URL('../../session-cases/normalization.json', import.meta.url)));
const llamaModulePath = 'apps/felan/dist/providers/llama/extension.js';
const inlineLlamaSource = '<inline:@felan-ai/felan/providers/llama>';
const captureMetadata = files => files['fixture.json'] === undefined
  ? rules.legacyFixture : JSON.parse(files['fixture.json']);
// A reference without a checkout was recorded when the original was the legacy checkout itself (before ADR-050).
const captureCheckout = ({ checkout = rules.legacyCheckout }) => {
  if (checkout === 'original') return join(rules.legacyCheckout, 'original');
  assert(isAbsolute(checkout) && resolve(checkout) === checkout, 'Invalid fixture checkout');
  return checkout;
};
const llamaSource = metadata => boundedText(join(captureCheckout(metadata), llamaModulePath), 128);
function* llamaCommands(frame) {
  const catalog = frame?.outcome === 'accepted' ? frame.result?.snapshot?.catalog
    : frame?.change?.type === 'catalog.updated' ? frame.change.catalog : undefined;
  if (!Array.isArray(catalog?.commands)) return;
  for (const command of catalog.commands) {
    if (command?.name === 'llama' && command.kind === 'extension' && command.scope === 'temporary') yield command;
  }
}
const uuid = new RegExp(rules.uuidPattern, 'g'), entry = new RegExp(rules.entryIdPattern, 'g');
const iso = new RegExp(rules.isoPattern), filenameDate = new RegExp(rules.transcriptDatePattern);
const oauthRandom = new RegExp(rules.oauthRandomPattern, 'g');
const savingsInstant = new RegExp(rules.savingsDocument.instantPattern);
const savingsDay = new RegExp(rules.savingsDocument.dayPattern);
const insightsInstant = new RegExp(rules.insightsDocument.instantPattern, 'g');
const insightsRangeDate = new RegExp(rules.insightsDocument.rangeDatePattern, 'gm');
const memoryProjectionPath = new RegExp(rules.memoryProjectionPathPattern, 'g');
const memoryRunSessionFile = new RegExp(rules.memoryRunSessionFilePattern);
const memoryRunWorkspace = new RegExp(rules.memoryRunWorkspacePattern);
const streamedMessage = new RegExp(rules.streamedMessagePattern);
// ADR-028. A child session's row and the projection row of its parent's streamed message are written
// by a tool call and by the 25 ms projection timer. Either can come first, in both daemons. When the
// message row was written directly before the child's row, exchange their write numbers.
function childSessionWriteOrder(store) {
  const projections = new Map((store.projections ?? []).map((row) => [row.ord, row]));
  for (const child of store.sessions ?? []) {
    const parent = JSON.parse(child.data).parent, before = projections.get(child.ord - 1);
    if (typeof parent !== 'string' || !before) continue;
    const [session, key] = JSON.parse(before.id);
    if (session === parent && streamedMessage.test(key)) [child.ord, before.ord] = [before.ord, child.ord];
  }
  return store;
}
// ADR-029. With the memory extension loaded, a run's idle frame and the projection flush that carries
// its last messages are written by two timers, and either can come first. Put the idle frame behind
// the flushed frames that directly follow it, and renumber the revisions of the group.
function runEndOrder(text) {
  const lines = text.split('\n');
  const rows = lines.map((line) => {
    if (!line) return undefined;
    try {
      const row = JSON.parse(line);
      return JSON.stringify(row) === line ? row : undefined;
    } catch { return undefined; }
  });
  const settles = rows.some((row) => row?.frame?.result?.snapshot?.catalog?.commands?.some?.((c) => c.name === rules.runEnd.command));
  if (!settles) return text;
  for (let i = 0; i < rows.length; i++) {
    const idle = rows[i]?.frame;
    if (idle?.change?.type !== 'run.updated' || idle.change.run?.state !== 'idle' || !Number.isSafeInteger(idle.rev)) continue;
    let end = i + 1;
    while (rows[end] && rows[end].connection === rows[i].connection && rows[end].frame.session === idle.session &&
      rows[end].frame.rev === idle.rev + end - i && rules.runEnd.flushed.includes(rows[end].frame.change?.type)) end++;
    const flushed = rows.slice(i + 1, end);
    if (!flushed.length) continue;
    for (const row of flushed) {
      if (row.frame.change.history?.revision === row.frame.rev) row.frame.change.history.revision--;
      row.frame.rev--;
    }
    idle.rev += flushed.length;
    rows.splice(i, end - i, ...flushed, rows[i]);
    for (let at = i; at < end; at++) lines[at] = JSON.stringify(rows[at]);
    i = end - 1;
  }
  return lines.join('\n');
}
// The dashboard is generated at the wall-clock time of the run. Session times come from the transcripts and stay.
function insightsClock(document) {
  const range = JSON.parse(document.data.dashboard).range;
  assert(typeof range?.to === 'string', 'Expected an insights dashboard range');
  return {
    ...document,
    markdown: document.markdown.replace(insightsRangeDate, '<date>'),
    data: { ...document.data, dashboard: document.data.dashboard.replace(insightsInstant, (_, name) => `<${name}>`) },
  };
}
function savingsClock(document) {
  const encoded = document.data.dashboard;
  const dashboard = JSON.parse(encoded);
  if (JSON.stringify(dashboard) !== encoded || !iso.test(dashboard.generatedAt)) return document;
  const today = dashboard.generatedAt.slice(0, 10);
  const dayOffset = day => savingsDay.test(day)
    ? `<day:${(Date.parse(day) - Date.parse(today)) / 86400000}>` : day;
  for (const range of dashboard.ranges) {
    range.to = dayOffset(range.to);
    if (range.from !== undefined) range.from = dayOffset(range.from);
    if (range.trend.granularity === 'day') {
      for (const point of range.trend.points) point.period = dayOffset(point.period);
    }
  }
  const current = dashboard.sessions[dashboard.currentSession];
  if (current && !current.extensions.length) current.lastDay = dayOffset(current.lastDay);
  return { ...document, data: { ...document.data, dashboard: JSON.stringify(dashboard).replace(savingsInstant, '<generatedAt>') } };
}
const epochMs = value => Number.isSafeInteger(value) && /^\d{13}$/.test(value);
const requestId = new RegExp(UUID_V7_PATTERN);
const lines = (text) => text?.trimEnd().split('\n').filter(Boolean).map((line) => JSON.parse(line)) ?? [];
function compact(text, indent, fn) {
  const value = JSON.parse(text), original = JSON.stringify(value, null, indent);
  // Whitespace, key order and escape changes are differences, even in nested SQLite JSON text.
  if (original !== text) return `noncanonical:${text}`;
  return JSON.stringify(fn(value), null, indent);
}
function htmlSession(raw) {
  const blocks = [...raw.matchAll(/(<script id="session-data" type="application\/json">)([^<]*)<\/script>/g)];
  assert.equal(blocks.length, 1, 'Expected one HTML session data block');
  const [{ index, 1: tag, 2: base64 }] = blocks;
  const bytes = Buffer.from(base64, 'base64');
  assert(base64 && bytes.toString('base64') === base64, 'Invalid HTML session data base64');
  const start = index + tag.length;
  return {
    html: raw.slice(0, start) + raw.slice(start + base64.length),
    data: new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(bytes),
  };
}
// A host registers with the platform under the machine's host name, which changes with the network
// the machine is on. Only the registration and pairing bodies carry it.
function hostName(text) {
  return text.split('\n').map((line) => {
    if (!line) return line;
    let row;
    try { row = JSON.parse(line); } catch { return line; }
    if (JSON.stringify(row) !== line) return line;
    let changed = false;
    const visit = (value) => {
      if (!value || typeof value !== 'object') return;
      if (typeof value.name === 'string' && ('daemonVersion' in value || 'installId' in value)) {
        value.name = '<host-name>';
        changed = true;
      }
      for (const child of Object.values(value)) visit(child);
    };
    visit(row.body);
    return changed ? JSON.stringify(row) : line;
  }).join('\n');
}

const chromeToolOutput = message => JSON.stringify({ operation: 'authorize', state: 'unavailable', message });
const portableChromeToolResult = chromeToolOutput('<fixture-chrome-unavailable>');

function fixtureRules(files) {
  const { root, uid, platform = 'darwin', composition, portableComposition, providerPort } = captureMetadata(files);
  assert(/^\/(?:[A-Za-z0-9._-]+\/)*felan-session-compare-(?:m1|s[1-9])$/.test(root) && Number.isSafeInteger(uid) && uid >= 0,
    'Invalid session comparison fixture metadata');
  const sha256 = value => createHash('sha256').update(value).digest('hex');
  const cwd = `${root}/work`, namespace = `cli-${sha256(`${root}/rt`).slice(0, 32)}`;
  const principal = `local:${uid}:${namespace}`, project = sha256(cwd);
  const escape = value => value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  const rootPath = new RegExp(`(?<![\\w.%~/\\\\-])${escape(root)}(?=$|[/\\s"'<>)\\]}:,;])`, 'g');
  const slug = `sessions/--${cwd.slice(1).replaceAll('/', '-')}--/`;
  const agent = '<fixture-root>/rt/agent/';
  const projectPath = `${agent}memory/v1/projects/${project}`;
  const rewritePath = (value, pathList = false) => {
    const path = value.replace(rootPath, '<fixture-root>')
      .replaceAll(agent + slug, `${agent}sessions/<cwd-dir>/`)
      .replaceAll(`${projectPath}/`, `${agent}memory/v1/projects/<project-key>/`);
    return pathList && path.startsWith(slug) ? `sessions/<cwd-dir>/${path.slice(slug.length)}` : path;
  };
  const chromeUnavailable = {
    darwin: 'This host cannot verify ownership of local Chrome.',
    linux: 'Existing-Chrome ownership verification is currently available only on macOS.',
  }[platform];
  const chromeToolResult = typeof chromeUnavailable === 'string' ? chromeToolOutput(chromeUnavailable) : undefined;
  const piMessagesUrl = Number.isInteger(providerPort) && providerPort > 0 && providerPort <= 65535
    ? `http://127.0.0.1:${providerPort}/v1/messages` : undefined;
  return { root, namespace, principal, project, rewritePath, composition, portableComposition, chromeUnavailable, chromeToolResult, piMessagesUrl };
}

function portableJsonPaths(text, { root, rewritePath }) {
  if (!text.includes(root)) return text;
  return text.replace(/("(?:\\.|[^"\\])*")(\s*:)?/g, (match, token, keySeparator) => {
    if (keySeparator || !token.includes(root)) return match;
    const value = JSON.parse(token);
    if (JSON.stringify(value) !== token) return match;
    const path = rewritePath(value);
    return path === value ? match : JSON.stringify(path);
  });
}

export const comparisonNormalizationRules = [
  'normalization: nonnegative durationMs numbers become <elapsed-ms>',
  'normalization: Wall time numbers in codemode tool result text become <seconds>',
  'normalization: built-in llama command source must match the capture checkout, including the 128-byte limit',
  'normalization: refused and stalled Codex upgrade fallback byte counts must match the captured POST',
  'normalization: Chrome ownership warnings and browser_authorize tool results must match the capture platform',
  'normalization: Linux foreground shell launch times distinguish the verified pending and started phases',
  'normalization: Powerline context estimates at attach must match the captured memory-only transcript before replacing its fixture path',
  'normalization: Pi Messages tool-addition, user, assistant and tool result clocks must match the session transcript and fit within the capture',
  'normalization: stored Pi Messages response failure URLs must match the recorded loopback provider port',
  'normalization: stored Pi Messages response failure detail clocks must fit between the first prompt and the failure',
];

const codemodeWallTime = text => typeof text === 'string'
  ? text.replace(/^Wall time \d+(?:\.\d+)? seconds$/gm, 'Wall time <seconds> seconds') : text;

function codemodeContent(content) {
  return Array.isArray(content) ? content.map(item => item?.type === 'text' && typeof item.text === 'string'
    ? { ...item, text: codemodeWallTime(item.text) } : item) : codemodeWallTime(content);
}

function codemodeProviderBody(body) {
  if (!body.includes('Wall time ') || !body.includes('"codemode"')) return body;
  let request;
  try { request = JSON.parse(body); } catch { return body; }
  if (!Array.isArray(request?.messages) || JSON.stringify(request) !== body) return body;
  const calls = new Map();
  for (const message of request.messages) {
    if (message.role === 'assistant' && Array.isArray(message.tool_calls)) {
      for (const call of message.tool_calls) calls.set(call.id, call.function?.name);
    }
    if (message.role === 'tool' && calls.get(message.tool_call_id) === 'codemode') {
      if (message.content !== undefined) message.content = codemodeContent(message.content);
    }
  }
  return JSON.stringify(request);
}

function chromeProviderBody(body, expected) {
  let request;
  try { request = JSON.parse(body); } catch { return body; }
  if (!Array.isArray(request?.messages) || JSON.stringify(request) !== body) return body;
  const calls = new Map();
  let changed = false;
  for (const message of request.messages) {
    if (message?.role === 'assistant' && Array.isArray(message.tool_calls)) {
      for (const call of message.tool_calls) {
        if (typeof call?.id === 'string') calls.set(call.id, call.function?.name);
      }
    }
    if (message?.role === 'tool' && calls.get(message.tool_call_id) === 'browser_authorize' && message.content === expected) {
      message.content = portableChromeToolResult;
      changed = true;
    }
  }
  return changed ? JSON.stringify(request) : body;
}

function chromeToolContent(content, type, expected) {
  return content.map(item => item?.type === type && item.text === expected
    ? { ...item, text: portableChromeToolResult } : item);
}

const isPiMessagesRequest = row => row.method === 'POST' && row.path === '/v1/messages' && row.headers?.accept === 'text/event-stream';

function piMessagesProviderBody(body, messagesBySession) {
  let request;
  try { request = JSON.parse(body); } catch { return body; }
  const recorded = messagesBySession.get(request?.options?.sessionId);
  const messages = request?.context?.messages;
  if (!recorded || typeof request?.model !== 'string' || !Array.isArray(messages) || JSON.stringify(request) !== body) return body;
  for (const message of messages) {
    const timedDuration = recorded.get(JSON.stringify(message));
    if (timedDuration === undefined) continue;
    message.timestamp = message.role === 'system' ? '<pi-tool-addition-time>' : '<pi-message-time>';
    if (timedDuration) message.durationMs = '<elapsed-ms>';
  }
  return JSON.stringify(request);
}

function* piMessagesFailureDiagnostics(entry) {
  const message = entry?.type === 'message' ? entry.message : undefined;
  if (message?.role !== 'assistant' || message.api !== 'pi-messages' || message.stopReason !== 'error' ||
    typeof message.provider !== 'string' || typeof message.model !== 'string' || !Array.isArray(message.diagnostics)) return;
  for (const diagnostic of message.diagnostics) {
    const details = diagnostic?.details;
    if (diagnostic?.type === 'pi_messages_response_failure' && details?.version === 1 &&
      details.provider === message.provider && details.model === message.model) {
      yield diagnostic;
    }
  }
}

function transcriptTime(row) {
  return typeof row.timestamp === 'string' && iso.test(row.timestamp) ? Date.parse(row.timestamp) : NaN;
}

function portablePiMessagesFailure(entry, expectedUrl, firstPrompt) {
  for (const { details, timestamp } of piMessagesFailureDiagnostics(entry)) {
    if (details.url !== expectedUrl) continue;
    details.url = 'http://127.0.0.1:<fixture-provider-port>/v1/messages';
    const messageTime = entry.message.timestamp;
    if (epochMs(details.timestampMs) && epochMs(messageTime) && epochMs(timestamp) &&
      firstPrompt <= details.timestampMs && details.timestampMs <= messageTime && messageTime <= timestamp && timestamp <= transcriptTime(entry)) {
      details.timestampMs = '<pi-response-failure-time>';
    }
  }
}

export function portablePiMessagesStacks(files) {
  const prefix = pathToFileURL(`${captureCheckout(captureMetadata(files))}/`).href;
  const result = { ...files };
  for (const [file, text] of Object.entries(files)) {
    if (!/^transcripts\/\d+\.jsonl$/.test(file) || !text.includes('pi_messages_response_failure')) continue;
    result[file] = text.split('\n').map(line => {
      if (!line.includes('pi_messages_response_failure')) return line;
      const entry = JSON.parse(line);
      if (JSON.stringify(entry) !== line) return line;
      for (const { error } of piMessagesFailureDiagnostics(entry)) {
        if (typeof error?.stack !== 'string') continue;
        error.stack = error.stack.replace(/^([ \t]+at (?:[^()\n]+ \()?)(file:\/\/[^()\s]+)(:\d+:\d+\)?)$/gm,
          (match, at, url, location) => url.startsWith(prefix)
            ? `${at}file:///fixture-checkout/${url.slice(prefix.length)}${location}` : match);
      }
      return JSON.stringify(entry);
    }).join('\n');
  }
  return result;
}

function portableProvider(text, original, fixture, piMessages) {
  const originals = original.split('\n');
  return text.split('\n').map((line, index) => {
    const chrome = fixture.chromeToolResult !== undefined && line.includes(fixture.chromeUnavailable);
    const pi = piMessages.size > 0 && line.includes('\\"context\\"');
    if (!pi && !chrome && !line.includes(fixture.root) && !line.includes('Wall time ')) return line;
    const row = JSON.parse(line);
    if (JSON.stringify(row) !== line || typeof row.body !== 'string') return line;
    let body = pi && isPiMessagesRequest(row)
      ? piMessagesProviderBody(row.body, piMessages) : row.body;
    body = codemodeProviderBody(portableJsonPaths(body, fixture));
    if (chrome && row.path === '/v1/chat/completions') body = chromeProviderBody(body, fixture.chromeToolResult);
    if (row.body === body) return line;
    if (row.bodyBase64 !== undefined) {
      // Check the exact compressed bytes before rewriting their fixture-dependent plaintext.
      const before = JSON.parse(originals[index]);
      if (row.bodyBase64 === zstdCompressSync(Buffer.from(before.body)).toString('base64')) row.bodyBase64 = '<verified-zstd>';
    }
    row.body = body;
    return JSON.stringify(row);
  }).join('\n');
}

export function normalized(files, { portableShellTimes = false } = {}) {
  const fixture = fixtureRules(files);
  const source = llamaSource(captureMetadata(files));
  if (typeof files['platform-http.jsonl'] === 'string') {
    files = { ...files, 'platform-http.jsonl': hostName(files['platform-http.jsonl']) };
  }
  const ids = new Map(), entries = new Map(), requests = new Map();
  const codemodeCalls = new Map(), firstPrompts = new Map(), transcriptPrompts = new Map(), piMessages = new Map();
  const fixtureJson = raw => portableJsonPaths(raw, fixture);
  const providerRequests = lines(files['provider-requests.jsonl']);
  const hasPiMessages = providerRequests.some(isPiMessagesRequest);
  const fallbackSizes = fallbackRequestSizes(providerRequests, fixtureJson);
  const estimates = new Map();
  const projections = new Map(), providerProjections = new Map();
  const memoryRuns = new Map(), memoryWorkspaces = new Map();
  const paths = JSON.parse(files['transcripts/paths.json'] ?? '[]');
  const startupTranscript = paths.length === 1 && files['provider-requests.jsonl'] === ''
    ? lines(files['transcripts/1.jsonl']) : undefined;
  const escaped = value => JSON.stringify(JSON.stringify(value).slice(1, -1)).slice(1, -1);
  for (const [index, path] of paths.entries()) {
    const file = `transcripts/${index + 1}.jsonl`;
    const rows = lines(files[file]);
    const id = rows[0]?.id;
    const memoryFile = path.match(memoryRunSessionFile);
    if (id && memoryFile?.[2] === id && id.replace(uuid, '') === '') {
      const workspace = new Map();
      for (const row of rows) {
        const cwd = row.message?.sections?.cwd;
        if (row.message?.role !== 'system' || typeof cwd !== 'string' || cwd.match(memoryRunWorkspace)?.[1] !== id) continue;
        const rewritten = cwd.replace(`/runs/${id}/workspace`, `/runs/<memory-session:${index + 1}>/workspace`);
        workspace.set(cwd, rewritten);
        memoryWorkspaces.set(cwd, rewritten);
      }
      memoryRuns.set(file, { id, filename: path.split('/').at(-1), date: memoryFile[1], workspace });
    }
    if (!id || !path.split('/').at(-1).match(/^\d{4}-\d{2}-\d{2}T\d{2}-\d{2}-\d{2}-\d{3}Z_/)
      || !path.endsWith(`_${id}.jsonl`)) continue;
    for (const row of rows) {
      if (row.type !== 'custom_message' || row.customType !== 'felan-memory-context' || typeof row.content !== 'string') continue;
      const rewritten = row.content.replace(memoryProjectionPath, value => value === id ? `<memory-session:${index + 1}>` : value);
      if (rewritten === row.content) continue;
      projections.set(row.content, rewritten);
      providerProjections.set(escaped(row.content), escaped(rewritten));
    }
  }
  for (const { frame } of lines(files['client-frames.jsonl'])) {
    requests.set(frame.id, frame.control ? { v: 1, id: frame.id, op: frame.op, params: frame.params } : frame);
    if (frame.op === 'prompt' && typeof frame.session === 'string' && typeof frame.id === 'string' && requestId.test(frame.id)) {
      firstPrompts.set(frame.session, Math.min(firstPrompts.get(frame.session) ?? Infinity, requestTimestamp(frame.id)));
    }
  }
  for (const file of Object.keys(files).filter((name) => /^(?:transcripts\/\d+|exports\/session)\.jsonl$/.test(name)).sort()) {
    const rows = lines(files[file]);
    const transcriptSession = file.startsWith('transcripts/') && rows[0]?.type === 'session' ? rows[0].id : undefined;
    const firstPrompt = firstPrompts.get(transcriptSession);
    if (firstPrompt !== undefined) transcriptPrompts.set(file, firstPrompt);
    for (const row of rows) {
      if (/^[a-f0-9]{8}$/.test(row.id) && !entries.has(row.id)) entries.set(row.id, `<entry:${entries.size + 1}>`);
      const m = row.message;
      if (hasPiMessages && firstPrompt !== undefined && row.type === 'message' && epochMs(m?.timestamp) && m.timestamp >= firstPrompt) {
        const assistant = m.role === 'assistant' && m.api === 'pi-messages', toolResult = m.role === 'toolResult';
        const toolAddition = m.role === 'system' && Array.isArray(m.toolsAdded) && m.toolsAdded.length > 0;
        const savedAt = transcriptTime(row);
        if ((assistant || toolResult || toolAddition || m.role === 'user') && m.timestamp <= savedAt) {
          const timedDuration = (assistant || toolResult) && Number.isSafeInteger(m.durationMs) &&
            m.durationMs >= 0 && m.durationMs <= savedAt - firstPrompt;
          if (!piMessages.has(transcriptSession)) piMessages.set(transcriptSession, new Map());
          piMessages.get(transcriptSession).set(JSON.stringify(m), timedDuration);
        }
      }
      if (m?.role === 'toolResult' && m.toolName === 'codemode' && typeof m.toolCallId === 'string' && rows[0]?.type === 'session') {
        const session = rows[0].id;
        if (!codemodeCalls.has(session)) codemodeCalls.set(session, new Set());
        codemodeCalls.get(session).add(m.toolCallId);
      }
    }
    for (const [id, estimate] of compactionEstimates(rows, fixtureJson)) {
      const previous = estimates.get(id);
      estimates.set(id, estimates.has(id) && (previous?.raw !== estimate.raw || previous?.portable !== estimate.portable)
        ? undefined : estimate);
    }
  }
  const owners = new Map(), pendingShellTimes = new Map();
  const serverFrames = lines(files['server-frames.jsonl']);
  if (portableShellTimes) {
    for (const { frame } of serverFrames) {
      const process = frame.change?.type === 'process.updated' ? frame.change.process : undefined;
      if (typeof process?.id !== 'string' || !process.id.startsWith('foreground:') || process.kind !== 'foreground' ||
        process.state !== 'running' || process.outputOffset !== 0 || !epochMs(process.startedAt)) continue;
      const launch = pendingShellTimes.get(process.id);
      if (!launch && process.controllable === false) pendingShellTimes.set(process.id, { pending: process.startedAt });
      else if (launch && process.controllable === true && launch.started === undefined) launch.started = process.startedAt;
    }
  }
  for (const { frame } of serverFrames) {
    if (frame.result?.operations && frame.result.identity) {
      owners.set(frame.result.identity.instanceId, frame.result.identity);
    }
  }
  const executionIds = new Set((JSON.parse(files['control-store.json'] ?? '{}').sessions ?? [])
    .map(({ data }) => JSON.parse(data)).filter((row) => row.execution).map((row) => row.id));
  const executionGenerations = new Map();
  const identifier = (id, version) => {
    if (!ids.has(id)) ids.set(id, `<uuid${version}:${ids.size + 1}>`);
    return ids.get(id);
  };
  const interactionIds = new Set(lines(files['server-frames.jsonl']).map(({frame}) => frame.change?.interaction?.id).filter(Boolean));
  const setupJobs = new Set(), setupPrompts = new Set();
  for (const { frame } of serverFrames) {
    if (!['host.setup.start', 'host.setup.read'].includes(requests.get(frame.re)?.op)) continue;
    if (frame.result?.id) setupJobs.add(frame.result.id);
    if (frame.result?.prompt?.id) setupPrompts.add(frame.result.prompt.id);
  }
  const generations = [...owners.values()];
  const starts = new Map();
  const result = {};
  function visit(o, k, parent, file, scriptCalls) {
    if (Array.isArray(o)) return o.map((x) => visit(x, '', o, file, scriptCalls));
    if (o !== null && typeof o === 'object') {
      if (file === 'server-frames.jsonl' && k === 'frame') scriptCalls = codemodeCalls.get(o.session ?? requests.get(o.re)?.session);
      if (fixture.chromeToolResult && Array.isArray(o.content)) {
        if (file.startsWith('transcripts/') && o.role === 'toolResult' && o.toolName === 'browser_authorize') {
          o = { ...o, content: chromeToolContent(o.content, 'text', fixture.chromeToolResult) };
        } else if (file === 'server-frames.jsonl' && o.role === 'tool' && o.details?.felanMessage?.kind === 'tool' &&
          o.details.felanMessage.name === 'browser_authorize') {
          o = { ...o, content: chromeToolContent(o.content, 'tool_result', fixture.chromeToolResult) };
        }
      }
      if (o.role === 'toolResult' && o.toolName === 'codemode' && Array.isArray(o.content)) {
        o = { ...o, content: codemodeContent(o.content) };
      }
      if (o.hint?.id === rules.insightsDocument.hint && typeof o.markdown === 'string' && typeof o.data?.dashboard === 'string') {
        o = insightsClock(o);
      }
      if (o.hint?.id === rules.savingsDocument.hint && typeof o.data?.dashboard === 'string') {
        o = savingsClock(o);
      }
      if (o.type === 'provider_transport_failure' && o.details?.phase === 'before_message_stream_start' &&
        o.details?.fallbackTransport === 'sse') {
        const raw = o.details.requestBytes, portable = fallbackSizes.get(raw);
        if (portable !== undefined && raw !== portable) o = { ...o, details: { ...o.details, requestBytes: `<fixture-payload-bytes:${portable}>` } };
      }
      if (o.customType === 'felan.compaction.v1' && o.details?.method === 'Native') {
        const estimate = estimates.get(o.entryId);
        if (estimate && estimate.raw === o.details.tokensBefore) {
          o = { ...o, details: { ...o.details, tokensBefore: `<fixture-estimate:${estimate.portable}>` } };
        }
      }
      const run = memoryRuns.get(file);
      const workspace = o.role === 'system' ? run?.workspace.get(o.sections?.cwd) : undefined;
      if (workspace) o = { ...o, sections: { ...o.sections, cwd: workspace } };
      return Object.fromEntries(Object.entries(o).map(([field, v]) => [field, visit(v, field, o, file, scriptCalls)]));
    }
    if (typeof o === 'number') {
      if (k === 'tokensBefore' && parent?.type === 'compaction') {
        const estimate = estimates.get(parent.id);
        if (estimate && estimate.raw === o) return `<fixture-estimate:${estimate.portable}>`;
      }
      if (rules.numberedEpochFields.includes(k) && epochMs(o)) {
        const launch = pendingShellTimes.get(parent?.id);
        if (file === 'server-frames.jsonl' && k === 'startedAt' && launch?.started >= launch?.pending &&
          o === launch.pending && parent.state === 'running' && parent.controllable === false && parent.outputOffset === 0) {
          return '<pending-shell-start>';
        }
        if (!starts.has(o)) starts.set(o, `<${k}:${starts.size + 1}>`);
        return starts.get(o);
      }
      if (k === 'expiresAt' && interactionIds.has(parent?.id) && Number.isSafeInteger(o) && /^\d{13}$/.test(o)) return '<interaction-expiry-ms>';
      if (rules.epochFields.includes(k) && Number.isSafeInteger(o) && /^\d{13}$/.test(o)) return '<epoch-ms>';
      if (rules.elapsedFields.includes(k) && Number.isFinite(o) && o >= 0) return '<elapsed-ms>';
    }
    if (typeof o !== 'string') return o;
    if (k === 'text' && parent?.type === 'tool_result' && scriptCalls?.has(parent.id) ||
      k === 'output' && parent?.name === 'codemode' && scriptCalls?.has(parent.id)) {
      o = codemodeWallTime(o);
    }
    if (file === 'server-frames.jsonl' && k === 'text' && parent?.id === 'notification:warning' &&
      parent.kind === 'notification' && parent.level === 'warning' && o === fixture.chromeUnavailable) {
      return '<fixture-chrome-unavailable>';
    }
    if (file === 'server-frames.jsonl' && k === 'output' && parent?.name === 'browser_authorize' &&
      parent.state === 'completed' && o === fixture.chromeToolResult) return portableChromeToolResult;
    const run = file === 'memory/run/manifest.json'
      ? [...memoryRuns.values()].find(run => run.id === parent?.sessionId)
      : memoryRuns.get(file);
    if (run && parent?.kind === 'memory' && parent.sessionId === run.id && parent.sessionFile === run.filename) {
      if (k === 'sessionFile') return o.replace(run.date, '<file-time>').replace(uuid, identifier);
      if (rules.memoryRunTimes.includes(k) && iso.test(o)) return '<iso-time>';
    }
    // A JavaScript stack trace names the absolute path of the checkout that recorded it.
    if (k === 'content' && parent?.customType === 'felan-memory-context' && file.startsWith('transcripts/')) {
      return fixture.rewritePath(projections.get(o) ?? o);
    }
    if (k === 'stack' && typeof parent?.message === 'string' && file.startsWith('transcripts/')) return '<stack>';
    if (k === 'markdown' && typeof parent?.title === 'string') o = o.replace(oauthRandom, (_, name) => `<${name}>`);
    if (file === 'control-store.json' && k === 'data' &&
      (typeof parent.id === 'string' || typeof parent.session === 'string' && Number.isSafeInteger(parent.seq))) {
      return compact(o, undefined, (row) => {
        if (rules.requestDigest === 'verify-canonical-sha256' && row.op && row.identity) {
          const valid = payload => createHash('sha256').update(payload).digest('hex') === row.identity.sha256;
          const req = requests.get(row.id);
          const stop = !req && row.op === 'host.stop';
          let payload = req ? canonicalRequestPayload(req) : undefined;
          const generation = stop ? generations.findIndex(expected => {
            payload = canonicalRequestPayload({ v: 1, id: row.id, op: row.op, params: { expected, mode: 'drain' } });
            return valid(payload);
          }) : -1;
          if (generation !== -1) generations.splice(0, generation + 1);
          if (req && valid(payload) || generation !== -1) {
            row.identity.sha256 = '<verified-request-digest>';
            if (row.identity.bytes === Buffer.byteLength(payload)) {
              const portable = fixtureJson(payload);
              if (portable !== payload) row.identity.bytes = `<fixture-payload-bytes:${Buffer.byteLength(portable)}>`;
            }
          }
          if ((req || stop) && row.retainUntil !== requestRetainUntil(row.id, row.admittedAt)) {
            row.retainUntil = `invalid retention: ${row.retainUntil - row.admittedAt}`;
          }
        }
        return visit(row, '', null, file);
      });
    }
    if (file === 'control-store.json' && k === 'value' && parent.key === rules.sqliteClockKey && /^\d{13}$/.test(o)) {
      return '<epoch-ms>';
    }
    if ((k === 'namespaceId' || file === 'control-store.json' && k === 'value' && parent.key === 'namespace') &&
      o === fixture.namespace) return '<fixture-namespace>';
    if (k === 'principal' && o === fixture.principal) return '<fixture-principal>';
    if (k === 'projectKey' && o === fixture.project) return '<project-key>';
    if ((k === 'providerDigest' || k === 'configDigest') && parent?.managerPackage === '@felan-ai/felan' &&
      o === fixture.composition?.[k]) return `<portable-composition:${fixture.portableComposition[k]}>`;
    const pathList = file === 'transcripts/paths.json';
    o = fixture.rewritePath(o, pathList);
    if (k === rules.isoField && iso.test(o)) return '<iso-time>';
    if (['createdAt', 'startedAt', 'completedAt'].includes(k) && iso.test(o) && (parent?.deliveryId || executionIds.has(parent?.id) || executionIds.has(parent?.agentId))) return '<iso-time>';
    if ((k === 'generation' && parent?.type === 'executions.changed' || k === 'executionsGeneration') && /^[0-9a-f]{64}$/.test(o)) {
      if (!executionGenerations.has(o)) executionGenerations.set(o, `<execution-generation:${executionGenerations.size + 1}>`);
      return executionGenerations.get(o);
    }
    if (executionIds.size && ['text', 'content', 'output'].includes(k) && /^(?:agent_id: |Execution completion(?:s)?:)/.test(o)) {
      return o.replace(uuid, (id, version) => executionIds.has(id) ? identifier(id, version) : id);
    }
    if (k === 'jobId' && setupJobs.has(o) || k === 'promptId' && setupPrompts.has(o)) return visit(o, 'id', parent, file);
    if (k === 'interaction' && parent?.phase && interactionIds.has(o)) return visit(o, 'interactionId', parent, file);
    if (k === 'source' && parent?.kind === 'automation' && o.startsWith('interaction:') && interactionIds.has(o.slice(12))) {
      return 'interaction:' + visit(o.slice(12), 'interactionId', parent, file);
    }
    if (k === 'firstKeptEntryId' && (parent?.type === 'compaction' || 'tokensBefore' in (parent ?? {})) ||
        k === 'fromId' && parent?.type === 'branch_summary') {
      return entries.get(o) ?? o;
    }
    if (!rules.idFields.includes(k) && !pathList && !(k === 'value' && parent?.key === rules.sqliteStoreIdKey)) {
      return o;
    }
    if (k === 'piPath' || k === 'parentSession' || pathList) o = o.replace(filenameDate, '<file-time>');
    if (pathList && [...memoryRuns.values()].some(run => o === `sessions/memory/${run.filename}`)) {
      o = o.replace(memoryRunSessionFile, 'sessions/memory/<file-time>_$2.jsonl');
    }
    return o.replace(uuid, identifier)
      .replace(entry, (id) => entries.get(id) ?? id);
  }
  for (const file of Object.keys(files).sort()) {
    if (file === 'fixture.json') continue;
    const raw = files[file];
    if (file === 'provider-requests.jsonl') {
      let compared = raw;
      for (const [before, after] of providerProjections) compared = compared.replaceAll(`\\"text\\":\\"${before}\\"`, `\\"text\\":\\"${after}\\"`);
      if (memoryWorkspaces.size) {
        const encode = value => JSON.stringify(`"messages":[${JSON.stringify(value)}`).slice(1, -1);
        compared = compared.split('\n').map(line => {
          if (!line) return line;
          const { body } = JSON.parse(line);
          const head = JSON.parse(body).messages?.[0];
          if (head?.role !== 'system' || typeof head.content !== 'string') return line;
          for (const [before, after] of memoryWorkspaces) {
            if (head.content.endsWith(before)) {
              return line.replace(encode(head), encode({ ...head, content: head.content.slice(0, -before.length) + after }));
            }
          }
          return line;
        }).join('\n');
      }
      result[file] = portableProvider(compared, raw, fixture, piMessages);
      continue;
    }
    if (file.startsWith('memory/') && file.endsWith('.md')) {
      result[file] = raw;
      continue;
    }
    const fn = (v) => {
      if (fixture.piMessagesUrl && /^transcripts\/\d+\.jsonl$/.test(file)) {
        portablePiMessagesFailure(v, fixture.piMessagesUrl, transcriptPrompts.get(file));
      }
      if (file === 'server-frames.jsonl') {
        const snapshot = v.frame?.result?.snapshot;
        const attach = requests.get(v.frame?.re);
        if (startupTranscript && snapshot?.session && attach?.op === 'attach' && attach.session === snapshot.session) {
          normalizePowerlineContext(snapshot, startupTranscript, `${fixture.root}/work`, fixtureJson);
        }
        for (const command of llamaCommands(v.frame)) {
          if (command.source === source) command.source = '<fixture-llama-command-source>';
        }
      }
      return visit(v, '', null, file);
    };
    if (file === 'exports/session.html') {
      const { html, data } = htmlSession(raw);
      result[file] = html;
      result[`${file}#session-data`] = compact(data, undefined, (value) => {
        assert(value && typeof value === 'object' && !Array.isArray(value), 'Expected an HTML session data object');
        return Object.fromEntries(Object.entries(value).map(([field, v]) =>
          [field, visit(v, field === 'leafId' ? 'branch' : field, value, file)]));
      });
    } else if (file.endsWith('.jsonl')) {
      const text = file === 'server-frames.jsonl' ? runEndOrder(raw) : raw;
      result[file] = text.split('\n').map((l) => l ? compact(l, undefined, fn) : '').join('\n');
    } else {
      const text = raw.trimEnd();
      result[file] = file === 'control-store.json'
        ? compact(text, 2, (store) => fn(childSessionWriteOrder(store))) + raw.slice(text.length)
        : compact(text, file === 'memory/run/manifest.json' ? 2 : undefined, fn) + raw.slice(text.length);
    }
  }
  return result;
}
// Replaces declared values with a token on both sides so later differences stay visible.
// A line that is not canonical JSON is left alone, so the canonical check still reports it.
export function applyDeclared(files, declared, used = new Set()) {
  const name = 'server-frames.jsonl', client = 'client-frames.jsonl';
  if (!declared?.serverFrames?.length || typeof files[name] !== 'string') return files;
  const source = declared.serverFrames.some((item) => item.name === 'llama-command-source')
    ? llamaSource(captureMetadata(files)) : undefined;
  const ultra = declared.serverFrames.some((item) => item.name === 'ultra-setup-provider');
  // The real TypeScript client asks for host.status right after hello when the daemon's provider
  // digest differs from its own. Drop exactly those requests and their replies.
  const probes = new Set(), previous = new Map();
  let clientText = files[client];
  if (declared.clientFrames?.length && typeof clientText === 'string') {
    clientText = clientText.split('\n').filter((line) => {
      if (!line) return true;
      let row;
      try { row = JSON.parse(line); } catch { return true; }
      const before = previous.get(row.connection);
      previous.set(row.connection, row.frame?.op);
      const probe = /^cli\d+$/.test(row.connection ?? '') && before === 'hello' && row.frame?.op === 'host.status' &&
        JSON.stringify(row.frame.params) === '{}';
      if (probe) {
        probes.add(row.frame.id);
        used.add('client-build-probe');
      }
      return !probe;
    }).join('\n');
  }
  const text = files[name].split('\n').filter((line) => {
    if (!line || !probes.size) return true;
    try { return !probes.has(JSON.parse(line).frame?.re); } catch { return true; }
  }).map((line) => {
    if (!line) return line;
    let row;
    try { row = JSON.parse(line); } catch { return line; }
    if (JSON.stringify(row) !== line) return line;
    const result = row.frame?.outcome === 'accepted' ? row.frame.result : undefined;
    let changed = false;
    if (typeof result?.composition?.providerDigest === 'string') {
      result.composition.providerDigest = '<declared:provider-digest>';
      used.add('provider-digest');
      changed = true;
    }
    // The original lists a provider that Pi's runtime registers and Felan did not ask for. The Rust
    // build does not offer it. The entry is dropped from a list of setup providers, and nothing else.
    if (ultra && Array.isArray(result?.providers) && result.providers.some((provider) => provider?.id === 'google-ai-ultra')) {
      result.providers = result.providers.filter((provider) => provider?.id !== 'google-ai-ultra');
      used.add('ultra-setup-provider');
      changed = true;
    }
    if (source) {
      for (const command of llamaCommands(row.frame)) {
        if (command.source !== source && command.source !== inlineLlamaSource) continue;
        command.source = '<declared:llama-command-source>';
        used.add('llama-command-source');
        changed = true;
      }
    }
    return changed ? JSON.stringify(row) : line;
  }).join('\n');
  return publicationBatches(responseFailureStack(responseFailureDiagnostic(transportFailureDiagnostic(streamingUsage(
    { ...files, [name]: text, ...(typeof clientText === 'string' && { [client]: clientText }) }, declared, used), declared, used), declared, used), declared, used), declared, used);
}

// TypeScript cuts a session's changes into publish requests by a 0 ms timer and by what arrives while a
// request is in flight. Rust publishes once it has taken every queued change. Consecutive publish
// requests for one session are joined: every event stays, in order, with the session row of the last request.
function publicationBatches(files, declared, used) {
  const name = 'platform-http.jsonl', path = '/rest/v1/rpc/publish_session_events';
  if (!declared?.platformRequests?.some((d) => d.name === 'publication-batches') || typeof files[name] !== 'string') return files;
  const out = [];
  let joined = false;
  for (const line of files[name].split('\n')) {
    let row;
    try { row = line ? JSON.parse(line) : undefined; } catch { row = undefined; }
    const publish = row?.path === path && JSON.stringify(row) === line && Array.isArray(row.body?.p_events) ? row : undefined;
    const last = out.at(-1)?.publish;
    if (publish && last && last.body.p_session?.session === publish.body.p_session?.session) {
      publish.body = { ...publish.body, p_events: [...last.body.p_events, ...publish.body.p_events] };
      out[out.length - 1] = { publish };
      joined = true;
    } else out.push(publish ? { publish } : { line });
  }
  if (joined) used.add('publication-batches');
  return { ...files, [name]: out.map((entry) => entry.publish ? JSON.stringify(entry.publish) : entry.line).join('\n') };
}

// A transport failure diagnostic in a stored assistant message. TypeScript stores a JavaScript stack
// and the runtime's error text, and adds the diagnostics key when the failure happens. Rust has no
// stack, reports its HTTP client's text and writes the key at a fixed place.
function transportFailureDiagnostic(files, declared, used) {
  if (!declared?.transcripts?.some((d) => d.name === 'transport-failure-diagnostic')) return files;
  const out = { ...files };
  for (const file of Object.keys(out).filter((f) => /^transcripts\/\d+\.jsonl$/.test(f))) {
    out[file] = out[file].split('\n').map((line) => {
      if (!line) return line;
      let row;
      try { row = JSON.parse(line); } catch { return line; }
      const message = row.message;
      const failures = message?.role === 'assistant' && Array.isArray(message.diagnostics)
        ? message.diagnostics.filter((d) => d?.type === 'provider_transport_failure' && d.error) : [];
      if (!failures.length || JSON.stringify(row) !== line) return line;
      for (const d of failures) {
        delete d.error.stack;
        d.error.message = '<declared:transport-failure-diagnostic>';
      }
      const { diagnostics, ...rest } = message;
      row.message = { ...rest, diagnostics };
      used.add('transport-failure-diagnostic');
      return JSON.stringify(row);
    }).join('\n');
  }
  return out;
}

// A failed request through pi-messages in a stored assistant message. TypeScript stores the stack of
// the JavaScript error. Rust has no such stack. Only the stack is left out: the error's name, message
// and code and every detail of the failure are compared.
function responseFailureStack(files, declared, used) {
  if (!declared?.transcripts?.some((d) => d.name === 'response-failure-stack')) return files;
  const out = { ...files };
  for (const file of Object.keys(out).filter((f) => /^transcripts\/\d+\.jsonl$/.test(f))) {
    out[file] = out[file].split('\n').map((line) => {
      if (!line) return line;
      let row;
      try { row = JSON.parse(line); } catch { return line; }
      const message = row.message;
      const failures = message?.role === 'assistant' && Array.isArray(message.diagnostics)
        ? message.diagnostics.filter((d) => d?.type === 'pi_messages_response_failure' && typeof d.error?.stack === 'string') : [];
      if (!failures.length || JSON.stringify(row) !== line) return line;
      for (const d of failures) delete d.error.stack;
      used.add('response-failure-stack');
      return JSON.stringify(row);
    }).join('\n');
  }
  return out;
}

// A Bedrock response failure in a stored assistant message. TypeScript sets errorMessage and then
// adds the diagnostics key, so the key follows errorMessage. Rust writes the key at a fixed place
// before it. Only the place of the key is left out of the comparison.
function responseFailureDiagnostic(files, declared, used) {
  if (!declared?.transcripts?.some((d) => d.name === 'response-failure-diagnostic-position')) return files;
  const out = { ...files };
  for (const file of Object.keys(out).filter((f) => /^transcripts\/\d+\.jsonl$/.test(f))) {
    out[file] = out[file].split('\n').map((line) => {
      if (!line) return line;
      let row;
      try { row = JSON.parse(line); } catch { return line; }
      const message = row.message;
      if (message?.role !== 'assistant' || !Array.isArray(message.diagnostics)
        || !message.diagnostics.some((d) => d?.type === 'bedrock_response_failure')
        || JSON.stringify(row) !== line) return line;
      const { diagnostics, ...rest } = message;
      row.message = { ...rest, diagnostics };
      used.add('response-failure-diagnostic-position');
      return JSON.stringify(row);
    }).join('\n');
  }
  return out;
}

// TypeScript serializes a streaming event after later provider chunks have changed the message it
// points at, so usage on a delta depends on network timing. Rust reports usage as of the event.
function streamingUsage(files, declared, used) {
  if (!declared?.nativeEvents?.some((d) => d.name === 'streaming-usage')) return files;
  const token = (event) => {
    if (event?.type !== 'message_update' || !/_(?:delta|start)$/.test(event.assistantMessageEvent?.type ?? '') ||
      event.usage === undefined) return false;
    event.usage = '<declared:streaming-usage>';
    used.add('streaming-usage');
    return true;
  };
  const rewrite = (text, pick) => text.split('\n').map((line) => {
    if (!line) return line;
    let row;
    try { row = JSON.parse(line); } catch { return line; }
    return JSON.stringify(row) === line && token(pick(row)) ? JSON.stringify(row) : line;
  }).join('\n');
  const out = { ...files };
  if (typeof out['server-frames.jsonl'] === 'string') {
    out['server-frames.jsonl'] = rewrite(out['server-frames.jsonl'], (row) => row.frame?.presentationEvent?.data);
  }
  if (typeof out['cli-output.jsonl'] === 'string') out['cli-output.jsonl'] = rewrite(out['cli-output.jsonl'], (row) => row);
  return out;
}
export function differences(expected, actual, declared, used) {
  if (declared) {
    expected = applyDeclared(expected, declared, used);
    actual = applyDeclared(actual, declared, used);
  }
  const portableShellTimes = [expected, actual].some(files => captureMetadata(files).platform === 'linux');
  const a = normalized(expected, { portableShellTimes }), b = normalized(actual, { portableShellTimes }), diffs = [];
  for (const name of new Set([...Object.keys(a), ...Object.keys(b)])) {
    if (a[name] === b[name]) continue;
    if (a[name] === undefined || b[name] === undefined) {
      diffs.push(`${name}: ${a[name] === undefined ? 'unexpected' : 'missing'} artifact`);
      continue;
    }
    const left = a[name].split('\n'), right = b[name].split('\n');
    let line = 0;
    while (left[line] === right[line]) line++;
    const x = left[line] ?? '<EOF>', y = right[line] ?? '<EOF>';
    let at = 0;
    while (at < x.length && x[at] === y[at]) at++;
    diffs.push(
      `${name}:${line + 1}:${at + 1} expected ${JSON.stringify(x.slice(Math.max(0, at - 28), at + 80))}, got ${
        JSON.stringify(y.slice(Math.max(0, at - 28), at + 80))
      }`,
    );
  }
  return diffs;
}
