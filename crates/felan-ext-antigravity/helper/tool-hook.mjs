
try {
  let input = '';
  for await (const chunk of process.stdin.setEncoding('utf8')) input += chunk;
  const name = JSON.parse(input)?.toolCall?.name;
  if (typeof name === 'string' && allowed.has(name)) {
    result = { decision: 'auto_approve' };
  }
} catch {}

console.log(JSON.stringify(result));
