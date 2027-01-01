const ms = elapsed => `${elapsed.toFixed(1)}ms`;

export function reportDaemonTiming(label, event, duration, detail = '') {
  const elapsed = duration === undefined ? '' : ` duration=${ms(duration)}`;
  console.error(`[daemon-timing] path=${label} ${event}${elapsed}${detail ? ` ${detail}` : ''}`);
}

function phases(started) {
  const observations = [];
  return {
    add(phase, detail) { observations.push({ phase, detail, elapsed: performance.now() - started }); },
    report(label, event) {
      const duration = observations.at(-1)?.elapsed ?? performance.now() - started;
      const timings = observations.map(({ phase, detail, elapsed }) =>
        `${phase}=${ms(elapsed)}${detail ? `(${JSON.stringify(detail)})` : ''}`).join(' ');
      reportDaemonTiming(label, event, duration, timings);
    },
  };
}

export function daemonProcessTiming(label, { reportStart = true } = {}) {
  let starting = reportStart ? phases(performance.now()) : undefined;
  const startupPhases = new Set();
  const mark = (phase, detail) => {
    if (!starting || startupPhases.has(phase)) return;
    startupPhases.add(phase);
    starting.add(phase, detail);
  };
  let stopping;
  const finishStart = (phase, detail) => {
    if (!starting) return;
    if (phase) mark(phase, detail);
    starting.report(label, 'start');
    starting = undefined;
  };
  const finishStop = () => {
    stopping?.report(label, 'stop');
    stopping = undefined;
  };
  return {
    mark,
    finishStart,
    finishStop,
    firstOutput(stream) { mark('first-output', stream); },
    stopRequest(method) {
      stopping ??= phases(performance.now());
      stopping.add('request', method);
    },
    stopAck(detail) { stopping?.add('ack', detail); },
    stopped(phase, detail) { stopping?.add(phase, detail); },
    exit(code, signal) {
      const detail = signal ?? `code=${code}`;
      finishStart('exit', detail);
      stopping ??= phases(performance.now());
      stopping.add('exit', detail);
    },
  };
}

export async function daemonTestTiming(label, name, runTest) {
  const started = performance.now();
  try { await runTest(); }
  finally { reportDaemonTiming(label, 'test', performance.now() - started, `name=${JSON.stringify(name)}`); }
}
