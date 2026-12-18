import { afterEach, expect, it } from 'vitest';
import { fixtures } from './fixtures/registry.js';
import { summaryFixture } from './fixtures/execution-summaries.js';

afterEach(async () => { for (const cleanup of fixtures.splice(0)) await cleanup(); });

it('measures cold and restarted listings of 300 finished children with 1 MiB transcripts', async () => {
  const f = await summaryFixture(300, 1024 * 1024);
  const start = performance.now(); const cold = f.host.listExecutions(); const coldMs = performance.now() - start;
  await f.host.settle();
  const restarted = f.restart();
  const warmStart = performance.now(); const warm = restarted.listExecutions(); const warmMs = performance.now() - warmStart;
  await restarted.settle();
  expect(cold).toHaveLength(300); expect(warm).toEqual(cold);
  console.log(JSON.stringify({ benchmark: 'retained-execution-list', children: 300, transcriptPayloadBytes: 1024 * 1024, coldMs, warmMs }));
}, 120_000);
