import { createHash, randomUUID } from 'node:crypto';
import { chmod, lstat, mkdir, open, rename, rm } from 'node:fs/promises';
import { join, resolve } from 'node:path';
import { AGENT_NAME, MCP_SERVER_NAME, MCP_TOOL_PREFIX } from './contracts.js';
import type { BridgedTool, SessionFiles, SessionFilesInput } from './contracts.js';

/** @internal */
export const TOOL_POLICY: string = `# Felan tool policy

You are running inside Felan. Felan owns every tool in this session.

- Use only the tools whose names start with \`${MCP_TOOL_PREFIX}\`.
- Never call a built-in Antigravity tool, such as a file, shell, browser, web, resource, task or subagent tool. Those calls are denied.
- The current directory is an empty scratch directory. Reach the user's project only through the \`${MCP_TOOL_PREFIX}\` tools, with the paths Felan gives you.
- The instructions below come from Felan. Where they name a tool, such as \`bash\` or \`read\`, call it as \`${MCP_TOOL_PREFIX}<name>\`.`;

// Titles and summaries run without tools. The tool policy would tell the model to use tools it does not have.
const TEXT_ONLY_POLICY = `# Felan request

Felan sent you one request to answer with text. You have no tools for it, so do not call any tool. Follow the instructions below and reply with the requested text only.`;

/** @internal */
export const DENY_RULES: readonly string[] = Object.freeze([
  'command(*)',
  'write_file(*)',
  'read_file(*)',
  'read_url(*)',
  'execute_url(*)',
  'download_url(*)',
]);

const MCP_NAME_LIMIT = 48;

const MCP_SHIM = `import { createConnection } from 'node:net';

const socket = createConnection({ path: process.argv[2] });
function close() {
  process.stdin.destroy();
  socket.destroy();
}
function fail() {
  process.exitCode = 1;
  close();
}

process.stdin.on('end', close).on('close', close).on('error', fail);
process.stdout.on('close', close).on('error', fail);
socket.on('end', close).on('close', close).on('error', fail);
socket.on('connect', () => process.stdin.pipe(socket));
socket.pipe(process.stdout, { end: false });
`;

// The hook approves exact names, not the prefix: a server the user configured as `felan_x` would share the prefix.
function toolHook(tools: readonly BridgedTool[]): string {
  return `const allowed = new Set(${JSON.stringify(tools.map(tool => MCP_TOOL_PREFIX + tool.mcpName))});
let result = ${JSON.stringify({
    decision: 'deny',
    reason: `Built-in Antigravity tools are disabled in this session. Use the ${MCP_TOOL_PREFIX} tools.`,
  })};

try {
  let input = '';
  for await (const chunk of process.stdin.setEncoding('utf8')) input += chunk;
  const name = JSON.parse(input)?.toolCall?.name;
  if (typeof name === 'string' && allowed.has(name)) {
    result = { decision: 'auto_approve' };
  }
} catch {}

console.log(JSON.stringify(result));
`;
}

export interface FelanToolLike {
  readonly name: string;
  readonly description?: string;
  readonly parameters?: unknown;
}

function isObjectSchema(value: unknown): value is Record<string, unknown> {
  if (value === null || typeof value !== 'object') return false;
  const prototype: unknown = Object.getPrototypeOf(value);
  return (prototype === Object.prototype || prototype === null)
    && (value as Record<string, unknown>).type === 'object';
}

function inputSchema(tool: FelanToolLike): Record<string, unknown> {
  if (tool.parameters === undefined) return { type: 'object', properties: {} };
  try {
    if (isObjectSchema(tool.parameters)) {
      const schema: unknown = JSON.parse(JSON.stringify(tool.parameters));
      if (isObjectSchema(schema)) return schema;
    }
  } catch (cause) {
    throw new Error(`Tool ${tool.name} must have a JSON object schema.`, { cause });
  }
  throw new Error(`Tool ${tool.name} must have a JSON object schema.`);
}

export function bridgeTools(tools: readonly FelanToolLike[]): BridgedTool[] {
  const names = new Set<string>();
  return tools.map(tool => {
    const base = tool.name.replace(/[^A-Za-z0-9_]/gu, '_').slice(0, MCP_NAME_LIMIT);
    let mcpName = base;
    for (let index = 2; names.has(mcpName); index++) {
      const suffix = `_${index}`;
      mcpName = base.slice(0, MCP_NAME_LIMIT - suffix.length) + suffix;
    }
    names.add(mcpName);
    return { name: tool.name, mcpName, description: tool.description ?? '', inputSchema: inputSchema(tool) };
  });
}

export function toolsFingerprint(tools: readonly BridgedTool[]): string {
  const data = tools.map(({ name, mcpName, description, inputSchema }) => [name, mcpName, description, inputSchema]);
  return createHash('sha256').update(JSON.stringify(data)).digest('hex');
}

/** @internal */
export function agentBody(systemPrompt: string, textOnly = false): string {
  return `${textOnly ? TEXT_ONLY_POLICY : TOOL_POLICY}\n\n${systemPrompt}`;
}

function shellQuote(value: string): string {
  return `'${value.replaceAll("'", "'\\''")}'`;
}

async function privateDir(path: string): Promise<void> {
  await mkdir(path, { mode: 0o700, recursive: true });
  if (!(await lstat(path)).isDirectory()) throw new Error(`Session path is not a directory: ${path}`);
  await chmod(path, 0o700);
}

async function writePrivateFile(path: string, contents: string): Promise<void> {
  const temp = `${path}.${randomUUID()}.tmp`;
  const file = await open(temp, 'wx', 0o600);
  try {
    try {
      await file.chmod(0o600);
      await file.writeFile(contents);
    } finally {
      await file.close();
    }
    await rename(temp, path);
  } finally {
    await rm(temp, { force: true });
  }
}

export async function writeSessionFiles(input: SessionFilesInput): Promise<SessionFiles> {
  const { dir, nodePath, socketPath, systemPrompt, tools, textOnly } = input;
  const configDir = join(dir, '.agents');
  const agentsDir = join(configDir, 'agents');
  const agentDir = join(agentsDir, AGENT_NAME);
  const shimPath = resolve(dir, 'mcp-shim.mjs');
  const hookPath = resolve(dir, 'tool-hook.mjs');
  for (const path of [dir, configDir, agentsDir, agentDir]) await privateDir(path);

  const agent = [
    '---',
    `name: ${AGENT_NAME}`,
    'description: Felan tool bridge agent.',
    'tools: []',
    'mainAgent: true',
    'subagent: false',
    '---',
    agentBody(systemPrompt, textOnly),
  ].join('\n');
  const mcpConfig = {
    mcpServers: {
      [MCP_SERVER_NAME]: {
        command: nodePath,
        args: [shimPath, socketPath],
        timeoutSeconds: -1,
        tools: Object.fromEntries(tools.map(tool => [tool.mcpName, { eager: true }])),
      },
    },
  };
  const hooks = {
    [`${MCP_SERVER_NAME}-tool-policy`]: {
      PreToolUse: [{
        matcher: '*',
        hooks: [{ type: 'command', command: `${shellQuote(nodePath)} ${shellQuote(hookPath)}`, timeout: 10 }],
      }],
    },
  };
  await writePrivateFile(join(agentDir, 'agent.md'), agent);
  await writePrivateFile(join(configDir, 'mcp_config.json'), JSON.stringify(mcpConfig));
  await writePrivateFile(join(configDir, 'hooks.json'), JSON.stringify(hooks));
  await writePrivateFile(shimPath, MCP_SHIM);
  await writePrivateFile(hookPath, toolHook(tools));

  return {
    dir,
    settingsJson: JSON.stringify({ permissions: { deny: DENY_RULES, allow: [`mcp(${MCP_SERVER_NAME}/*)`] } }),
  };
}

export async function removeSessionFiles(dir: string): Promise<void> {
  await rm(dir, { recursive: true, force: true });
}
