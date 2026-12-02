export async function load(url, context, nextLoad) {
  if (url.endsWith('/packages/ext-web-access/dist/ssrf.js')) {
    return {
      format: 'module', shortCircuit: true,
      source: `export function endpointSsrfSettings() { return {}; }
        export async function fetchRemoteUrl(url, init) {
          const headers = new Headers(init.headers);
          headers.set('x-fixture-headers', JSON.stringify(Object.fromEntries(headers)));
          headers.set('x-original-url', String(url));
          headers.set('x-fixture-index', String(globalThis.fixtureIndex++));
          const response = await fetch(process.env.PROVIDER_FIXTURE_URL, { ...init, headers, redirect: 'manual' });
          if(response.headers.has('x-fixture-error')) { await response.body?.cancel(); throw Error(response.headers.get('x-fixture-error')); }
          return response;
        }`,
    };
  }
  return nextLoad(url, context);
}
