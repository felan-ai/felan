export function toolCli({ script: { steps }, openMcp, rpc, trace, wait, answer }) {
  return {
    async user() {
      await openMcp();
      const replies = new Map();
      for (const step of steps) {
        if (step.call) {
          const { name, id, key = id } = step.call;
          replies.set(key, rpc('tools/call', { name, arguments: { ignored: true }, _meta: { 'claudecode/toolUseId': id } }));
        } else if (step.wait) {
          await rpc('ping');
          if (!await wait(step.wait)) return;
        } else {
          trace({ reply: step.reply, result: await replies.get(step.reply) });
        }
      }
      answer('MCP fixture complete');
    },
  };
}
