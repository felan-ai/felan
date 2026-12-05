import assert from 'node:assert/strict';
import { existsSync } from 'node:fs';
import { join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';

export const CallToolRequestSchema = { method: 'tools/call' };
export const ListToolsRequestSchema = { method: 'tools/list' };
export class McpServer {
  handlers = new Map();
  server = { setRequestHandler: (schema, handler) => this.handlers.set(schema.method, handler) };
}

export function query({ prompt, options }) {
  const messages = (async function* () {
    for await (const input of prompt) {
      assert.match(JSON.stringify(input), /Read fixture\.txt\./);
      const release = join(options.cwd, 'claude-sdk-release');
      const deadline = performance.now() + 10_000;
      while (!existsSync(release)) {
        assert(performance.now() < deadline, 'The fixture never released the Claude SDK reply');
        await sleep(10);
      }
      yield { type: 'system', subtype: 'init', session_id: 'fa4e0000-0000-4000-8000-000000000001' };
      const id = 'toolu_fixture_read';
      yield { type: 'assistant', message: { id: 'msg_fixture_tool', content: [{
        type: 'tool_use', id, name: 'mcp__custom-tools__read', input: { file_path: 'fixture.txt' },
      }] } };
      const server = options.mcpServers['custom-tools'].instance;
      const result = await server.handlers.get('tools/call')({ params: { name: 'read', _meta: { 'claudecode/toolUseId': id } } });
      assert(!result.isError);
      assert.equal(result.content[0].text.trim(), 'A violet bicycle.');
      yield { type: 'assistant', message: { id: 'msg_fixture_reply', content: [{ type: 'text', text: 'Read the violet bicycle note.' }] } };
      yield { type: 'result', subtype: 'success', result: 'Read the violet bicycle note.' };
    }
  })();
  messages.supportedModels = async () => [{ value: 'haiku', resolvedModel: 'claude-haiku-4-5' }];
  messages.applyFlagSettings = async () => {};
  messages.interrupt = async () => {};
  messages.close = () => {};
  return messages;
}
