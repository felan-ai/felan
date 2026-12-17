const until = text => ({ wait: { text, timeoutMs: 12000 } });

export default [{
  id: 'mermaid',
  workingIndicatorFrame: true,
  steps: [
    { prompt: 'Draw a flowchart and a sequence diagram.' },
    until('Request accepted'),
    { checkpoint: 'streaming' },
    { release: 'mermaid-tail' },
    until('Both diagrams are complete.'),
    { wait: { idle: true, timeoutMs: 12000 } },
    { checkpoint: 'final' },
  ],
  provider: [{ parts: [
    { text: '```mermaid\nflowchart LR\nA[Source] --> B[Target]\n```\n\n```mermaid\nsequenceDiagram\nA->>B: Request accepted\n' },
    { after: 'mermaid-tail', text: 'B-->>A: Response ready\n```\n\nBoth diagrams are complete.' },
  ] }],
}];
