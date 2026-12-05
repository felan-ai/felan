import assert from 'node:assert/strict';

// With FELAN_DAEMON_FIXTURE_HOST_IO=1 the TypeScript provider gets no command runner. It then reports
// that this host cannot verify Chrome, and never lists processes or reads Chrome's files. The Rust
// binary does the same (ADR-027). An unknown build stops the daemon instead of running unpatched.
export function fixtureChromeDiscoverySource(source) {
  const real = "    const run = options.run ?? (runtime?.kind === 'host'\n";
  assert.equal(source.split(real).length, 2, 'Unknown Chrome discovery build. Refusing to start.');
  return source.replace(real,
    "    const run = process.env.FELAN_DAEMON_FIXTURE_HOST_IO === '1' ? undefined : options.run ?? (runtime?.kind === 'host'\n");
}
