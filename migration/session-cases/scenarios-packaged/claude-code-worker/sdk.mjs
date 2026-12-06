import assert from 'node:assert/strict';
import { appendFileSync } from 'node:fs';
import { join } from 'node:path';
import { query as probe } from '../../fixtures/claude-sdk.mjs';

export { CallToolRequestSchema, ListToolsRequestSchema, McpServer } from '../../fixtures/claude-sdk.mjs';

const summary = '# Memory summary\n\nThe violet bicycle is in the shed.\n';
let count = 0;

export function query({ prompt, options }) {
  const server = options.mcpServers?.['custom-tools']?.instance;
  if (!server) return probe({ prompt, options });

  const query = ++count;
  const name = options.cwd.endsWith('/workspace') ? 'worker' : 'parent';
  const log = (event, data) => appendFileSync(join(process.env.HOME, 'claude-queries.jsonl'),
    JSON.stringify({ name, pid: process.pid, query, event, ...data }) + '\n');
  const messages = (async function* () {
    const tools = await server.handlers.get('tools/list')();
    log('open', { cwd: options.cwd, tools: tools.tools.map(tool => tool.name), nativeTools: options.tools,
      systemPrompt: name === 'worker' ? options.systemPrompt : undefined });
    const sessionId = name === 'worker' ? 'fa4e0000-0000-4000-8000-000000000001' : 'fa4e0000-0000-4000-8000-000000000002';
    yield { type: 'system', subtype: 'init', session_id: sessionId };
    for await (const input of prompt) {
      turn++;
      log('prompt', name === 'parent' ? { turn } : undefined);
      if (name === 'worker') {
        assert.match(JSON.stringify(input), /memory/i);
        const id = 'toolu_fixture_write';
        yield { type: 'assistant', message: { id: 'msg_fixture_tool', content: [{
          type: 'tool_use', id, name: 'mcp__custom-tools__write', input: { file_path: '.memory/summary.md', content: summary },
        }] } };
        const result = await server.handlers.get('tools/call')({ params: { name: 'write', _meta: { 'claudecode/toolUseId': id } } });
        assert(!result.isError, JSON.stringify(result));
        log('tool result', { result: result.content });
      }
      const answer = name === 'worker' ? 'Updated the memory summary.' : `The bicycle is violet. Reply ${turn}.`;
      yield { type: 'assistant', message: { id: `msg_fixture_reply_${turn}`, content: [{ type: 'text', text: answer }] } };
      yield { type: 'result', subtype: 'success', result: answer };
    }
  })();
  let turn = 0;
  messages.applyFlagSettings = async () => {};
  messages.interrupt = async () => {};
  messages.close = () => log('close');
  return messages;
}
