export function liveCli({ init, send, answer, rpc, openMcp, trace }) {
  return {
    async user(_, turn) {
      if (turn !== 1) { answer('next answer'); return; }
      await openMcp();
      init();
      const ids = ['alpha', 'beta'];
      send({ type: 'assistant', message: { id: 'm1', content: ids.map(id => ({
        type: 'tool_use', id, name: 'mcp__custom-tools__read', input: { file_path: id },
      })) } });
      const pending = ids.toReversed().map(id => rpc('tools/call', {
        name: 'read', arguments: { file_path: id }, _meta: { 'claudecode/toolUseId': id },
      }));
      await rpc('ping');
      trace({ parked: ids.toReversed() });
      const results = await Promise.all(pending);
      trace({ results });
      answer(results.map(result => result.content[0].text).join('/'));
    },
  };
}
