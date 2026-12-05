import { spawnSync } from 'node:child_process';
import { mkdtemp, readFile, readdir, stat, symlink } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { expect, it } from 'vitest';
import { agentBody, bridgeTools, DENY_RULES, removeSessionFiles, TOOL_POLICY, toolsFingerprint, writeSessionFiles } from '../src/session-files.js';

const EXPECTED_POLICY = [
  '# Felan tool policy',
  '',
  'You are running inside Felan. Felan owns every tool in this session.',
  '',
  '- Use only the tools whose names start with `mcp_felan_`.',
  '- Never call a built-in Antigravity tool, such as a file, shell, browser, web, resource, task or subagent tool. Those calls are denied.',
  '- The current directory is an empty scratch directory. Reach the user\'s project only through the `mcp_felan_` tools, with the paths Felan gives you.',
  '- The instructions below come from Felan. Where they name a tool, such as `bash` or `read`, call it as `mcp_felan_<name>`.',
].join('\n');

it('maps tool names to unique MCP names and copies JSON schemas', () => {
  const kind = Symbol('TypeBox.Kind');
  const schema = { type: 'object', [kind]: 'Object', properties: { path: { type: 'string', [kind]: 'String' } } };
  const longName = 'x'.repeat(48);
  const tools = bridgeTools([
    { name: 'read-file', description: 'Read a file', parameters: schema },
    { name: 'read_file_2' },
    { name: 'read/file' },
    { name: 'read💡file' },
    { name: longName },
    { name: `${longName}-suffix` },
  ]);
  expect(tools.map(tool => tool.mcpName)).toEqual([
    'read_file', 'read_file_2', 'read_file_3', 'read_file_4', longName, `${'x'.repeat(46)}_2`,
  ]);
  expect(tools[0]).toStrictEqual({
    name: 'read-file',
    mcpName: 'read_file',
    description: 'Read a file',
    inputSchema: { type: 'object', properties: { path: { type: 'string' } } },
  });
  expect(tools[1]).toStrictEqual({
    name: 'read_file_2',
    mcpName: 'read_file_2',
    description: '',
    inputSchema: { type: 'object', properties: {} },
  });
  schema.properties.path.type = 'number';
  expect(tools[0]?.inputSchema).toEqual({ type: 'object', properties: { path: { type: 'string' } } });
});

it('rejects invalid schemas and reports the tool name', () => {
  class ObjectSchema {
    readonly type = 'object';
  }
  for (const parameters of [{ type: 'string' }, ['object'], null, new ObjectSchema(), {
    type: 'object', toJSON: () => 'object',
  }]) {
    expect(() => bridgeTools([{ name: 'broken-tool', parameters }])).toThrow('Tool broken-tool');
  }
});

it('fingerprints the whole ordered catalog', () => {
  const tools = bridgeTools([{ name: 'read' }, { name: 'write' }]);
  const fingerprint = toolsFingerprint(tools);
  expect(fingerprint).toMatch(/^[a-f0-9]{64}$/);
  expect(toolsFingerprint(structuredClone(tools))).toBe(fingerprint);
  expect(toolsFingerprint([...tools].reverse())).not.toBe(fingerprint);
  for (const change of [
    { name: 'other' }, { mcpName: 'other' }, { description: 'Other' }, { inputSchema: { type: 'object' } },
  ]) {
    expect(toolsFingerprint(tools.map((tool, i) => i === 0 ? { ...tool, ...change } : tool))).not.toBe(fingerprint);
  }
});

it.skipIf(process.platform === 'win32')('writes private agent files and runs the shell-quoted fail-closed hook', async ({ onTestFinished }) => {
  const root = await mkdtemp(join(tmpdir(), 'felan-agy-test-'));
  onTestFinished(() => removeSessionFiles(root));
  const dir = join(root, "session dir's cwd");
  const nodePath = join(root, "node path's executable");
  await symlink(process.execPath, nodePath);
  const socketPath = join(root, 'mcp.sock');
  const tools = bridgeTools([{ name: 'read-file' }, { name: '__proto__' }]);
  const systemPrompt = '  Follow these instructions.\n\nUse the `read-file` tool.\n';
  const expectedDeny = ['command(*)', 'write_file(*)', 'read_file(*)', 'read_url(*)', 'execute_url(*)', 'download_url(*)'];
  expect(TOOL_POLICY).toBe(EXPECTED_POLICY);
  expect(agentBody(systemPrompt)).toBe(`${EXPECTED_POLICY}\n\n${systemPrompt}`);
  expect(agentBody(systemPrompt, true)).toMatch(/^# Felan request\n\n[^\n]*do not call any tool[^\n]*\n\n {2}Follow these instructions\./);
  expect(agentBody(systemPrompt, true)).not.toContain('mcp_felan_');
  expect(DENY_RULES).toEqual(expectedDeny);
  expect(await writeSessionFiles({ dir, nodePath, socketPath, tools, systemPrompt })).toEqual({
    dir,
    settingsJson: JSON.stringify({ permissions: { deny: expectedDeny, allow: ['mcp(felan/*)'] } }),
  });

  const agentDir = join(dir, '.agents', 'agents', 'felan');
  const agentPath = join(agentDir, 'agent.md');
  const mcpConfigPath = join(dir, '.agents', 'mcp_config.json');
  const hooksPath = join(dir, '.agents', 'hooks.json');
  const shimPath = join(dir, 'mcp-shim.mjs');
  const hookPath = join(dir, 'tool-hook.mjs');
  for (const path of [dir, join(dir, '.agents'), join(dir, '.agents', 'agents'), agentDir]) {
    expect((await stat(path)).mode & 0o777, path).toBe(0o700);
  }
  for (const path of [agentPath, mcpConfigPath, hooksPath, shimPath, hookPath]) {
    expect((await stat(path)).mode & 0o777, path).toBe(0o600);
  }
  expect(await readFile(agentPath, 'utf8')).toBe([
    '---',
    'name: felan',
    'description: Felan tool bridge agent.',
    'tools: []',
    'mainAgent: true',
    'subagent: false',
    '---',
    EXPECTED_POLICY,
    '',
    systemPrompt,
  ].join('\n'));
  expect(JSON.parse(await readFile(mcpConfigPath, 'utf8'))).toEqual({
    mcpServers: { felan: {
      command: nodePath,
      args: [shimPath, socketPath],
      timeoutSeconds: -1,
      tools: { read_file: { eager: true }, ['__proto__']: { eager: true } },
    } },
  });
  const hooks: unknown = JSON.parse(await readFile(hooksPath, 'utf8'));
  const command = `'${root}/node path'\\''s executable' '${root}/session dir'\\''s cwd/tool-hook.mjs'`;
  expect(hooks).toEqual({
    'felan-tool-policy': { PreToolUse: [{ matcher: '*', hooks: [{ type: 'command', command, timeout: 10 }] }] },
  });

  const deny = {
    decision: 'deny',
    reason: 'Built-in Antigravity tools are disabled in this session. Use the mcp_felan_ tools.',
  };
  for (const [input, decision] of [
    [JSON.stringify({ toolCall: { name: 'mcp_felan_read_file', args: {} } }), { decision: 'auto_approve' }],
    [JSON.stringify({ toolCall: { name: 'read_file', args: {} } }), deny],
    [JSON.stringify({ toolCall: { name: 'mcp_felan_other', args: {} } }), deny],
    [JSON.stringify({ toolCall: { name: 'mcp_felan_read_file_extra', args: {} } }), deny],
    [JSON.stringify({ toolCall: { args: {} } }), deny],
    ['not JSON', deny],
  ] as const) {
    const result = spawnSync('/bin/sh', ['-c', command], { input, encoding: 'utf8' });
    expect(result.error).toBeUndefined();
    expect(result.status, result.stderr).toBe(0);
    expect(JSON.parse(result.stdout)).toEqual(decision);
  }

  await writeSessionFiles({ dir, nodePath, socketPath, tools: [], systemPrompt: 'Replacement' });
  expect(await readFile(agentPath, 'utf8')).toMatch(/\n\nReplacement$/u);
  expect(await readdir(agentDir)).toEqual(['agent.md']);
  await removeSessionFiles(dir);
  await expect(stat(dir)).rejects.toMatchObject({ code: 'ENOENT' });
  await removeSessionFiles(dir);
});
