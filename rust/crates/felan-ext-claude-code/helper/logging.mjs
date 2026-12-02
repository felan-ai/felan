import {appendFileSync, mkdirSync as makeLogDirectory, realpathSync as resolveLogPath} from 'node:fs';
import {dirname, join as joinLogPath} from 'node:path';
import {randomUUID as logId} from 'node:crypto';

export function logPaths(agentDir, env = process.env) {
  return {
    debug: env.CLAUDE_BRIDGE_DEBUG_PATH || joinLogPath(agentDir, 'claude-bridge.log'),
    diagnostic: joinLogPath(agentDir, 'claude-bridge-diag.log'),
  };
}

function queryLogs(agentDir, op) {
  const paths = logPaths(agentDir);
  const enabled = process.env.CLAUDE_BRIDGE_DEBUG === '1';
  const instance = logId().slice(0, 8);
  const stamp = () => new Date().toISOString();
  const append = (path, line) => {
    try {
      makeLogDirectory(dirname(path), {recursive:true});
      appendFileSync(path, `${line}\n`, {mode:0o600});
    } catch { /* Logging must not end a query. */ }
  };
  const debug = message => {
    if (enabled) append(paths.debug, `[${stamp()}] [${instance}] ${message}`);
  };
  const diagnostic = (label, data) => {
    append(paths.diagnostic, JSON.stringify({ts:stamp(),moduleInstanceId:instance,label,...data}));
    debug(`DIAG: ${label} (see ${paths.diagnostic})`);
  };
  const tag = op === 'probe' ? 'supported-models' : op === 'summary' ? 'compact-summary' : 'provider';
  const cli = {};
  if (enabled && (op === 'query' || op === 'summary' || op === 'probe')) {
    const directory = joinLogPath(dirname(paths.debug), 'cc-cli-logs');
    try { makeLogDirectory(directory,{recursive:true}); } catch {}
    cli.debug = true;
    cli.debugFile = joinLogPath(directory, `${stamp().replace(/[:.]/g,'-')}-${tag}-${instance}.log`);
    debug(`cli-debug: ${tag} → ${cli.debugFile}`);
    cli.stderr = data => {
      for (const line of data.split(/\r?\n/)) if (line) debug(`[cli-stderr ${tag}] ${line}`);
    };
  }
  return {
    cli, debug, diagnostic, enabled,
    record(message) {
      if (op === 'query' && process.env.CLAUDE_BRIDGE_RECORD_STREAM) {
        append(process.env.CLAUDE_BRIDGE_RECORD_STREAM, JSON.stringify(message));
      }
    },
    integrity(message, cwd, path) {
      debug(`WARNING session verify: ${message}`);
      let realpath;
      try { realpath = resolveLogPath(cwd); } catch (error) { realpath = `<failed: ${error.message}>`; }
      diagnostic('session_verify_fail', {msg:message,jsonlPath:path,cwd,realpath,claudeConfigDir:process.env.CLAUDE_CONFIG_DIR ?? null});
      return `Session file issue: ${message}\nSee the @felan-ai/ext-claude-code README (Compatibility section) and run /claude-code status for troubleshooting.` +
        (enabled ? ` Debug log: ${paths.debug}. Review it for private data before sharing.` : ` Rerun with CLAUDE_BRIDGE_DEBUG=1 to capture a debug log.`);
    },
  };
}
