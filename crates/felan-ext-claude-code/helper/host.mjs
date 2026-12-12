import { readFileSync as readRequest } from 'node:fs';

const request = JSON.parse(readRequest(0, 'utf8'));
const logs = queryLogs(request.agentDir, 'query');
if (request.label) {
  logs.diagnostic(request.label, request.data);
} else {
  const warnings = [];
  const resume = rebuild(request.cwd, request.model, request.history, request.previous, request.rotate,
    (message, path) => warnings.push(logs.integrity(message, request.cwd, path)));
  process.stdout.write(JSON.stringify({ resume, warnings }));
}
