const model = (id, value, extra = {}, status = {}) => ({ id, status: { value, ...status }, ...extra });
const loaded = model('owner/chat 力&+', 'loaded', { aliases: ['chat'], architecture: { input_modalities: ['text', 'image'] }, meta: { n_ctx: 4096, n_ctx_train: 32768 } }, { args: ['--ctx-size', '8192'] });
const sleeping = model('sleeping', 'sleeping', { meta: { n_ctx: 0, n_ctx_train: 2048 } }, { args: ['--ctx-size', 'NaN', '-c', '-1', '-ctx', '0x4000'] });
const unloaded = model('unloaded-gguf', 'unloaded', { source: 'cache' });
const preset = model('preset', 'unloaded', { source: 'preset', meta: { n_ctx_train: 32768 } }, { args: ['-ctx', '9007199254740992', '--ctx-size', '8.5'] });
const failed = model('failed', 'unloaded', { source: 'preset' }, { failed: true, exit_code: 3 });
const nonPreset = model('non-preset-with-context', 'unloaded', { source: 'cache', context_length: 16384 });
const failedNonPreset = model('failed-non-preset', 'unloaded', { source: 'cache', context_length: 8192 }, { failed: true });
const decision = model('decision', 'loaded', { architecture: { input_modalities: ['image'], output_modalities: ['decisions'] } });
const hybrid = model('hybrid', 'sleeping', { architecture: { input_modalities: ['image'], output_modalities: ['decisions', 'text'] }, meta: { n_ctx_train: 750 } });
const catalog = [loaded, sleeping, unloaded, preset, failed, decision, hybrid, model('loading', 'loading'), model('download', 'downloading')];
const stored = [
  { id: 'preset', provider: 'llama.cpp', api: 'openai-completions', contextWindow: 8192 },
  { id: 'preset', provider: 'llama.cpp', api: 'llama-cpp-classify', type: 'classifier', contextWindow: 65536 },
  { id: 'decision', provider: 'llama.cpp', api: 'typesafe-system-one', type: 'classifier', contextWindow: 131072 },
  { id: 'wrong', provider: 'other', api: 'openai-completions', contextWindow: 4 },
  { id: 'wrong', provider: 'llama.cpp', api: 'openai-responses', contextWindow: 4 },
  { id: 'wrong', provider: 'llama.cpp', api: 'openai-completions', type: 'image', contextWindow: 4 },
];
const credential = { type: 'api_key', key: 'llama-fixture-key', env: { LLAMA_BASE_URL: '$LLAMA/router/v1/?ignore=1#fragment', FIXTURE_EXTRA: 'value' } };
const router = '/router';
const ly = '/llama';
const hf = '/hf';
const modelProps = ({ id }) => `/props?${new URLSearchParams({ model: id, autoload: 'false' })}`;
const props = modelProps(loaded);
const reply = (json, extra = {}) => ({ json, ...extra });
const list = (data, extra) => reply({ data }, extra);
const status = (status, extra) => ({ status, ...extra });
const event = (name, data, id = 'target') => `data: ${JSON.stringify({ model: id, event: name, data })}\n\n`;
const c = (name, op, args = {}, routes = {}) => ({ module: 'client', name, op, args, routes });
const h = (name, op, args = {}, routes = {}) => ({ module: 'huggingface', name, op, args, routes });
const p = (name, op, args = {}, routes = {}) => ({ module: 'provider', name, op, args, routes });
const routerRoutes = (global, local = reply({ chat_template: '{{ enable_thinking }}' })) => ({
  [`GET ${router}/models`]: [list(catalog)], [`GET ${router}/props`]: [global], [`GET ${router}${props}`]: [local],
  [`GET ${router}${modelProps(sleeping)}`]: [reply({})], [`GET ${router}${modelProps(hybrid)}`]: [reply({})],
});
const routerList = (data = []) => ({ [`GET ${router}/models`]: [list(data)] });
const effortCaps = (...levels) => ({ chat_template_caps: { reasoning_effort_levels: levels } });
const thinkingRoutes = (...templates) => ({ ...routerList([loaded]), [`GET ${router}${props}`]: templates.map(template => reply(template)) });
const kindCatalog = [
  model('org/draft:Q8', 'unloaded', { source: 'cache' }),
  model('org/model:Q4', 'unloaded', { source: 'cache' }),
  model('org/draft:Q4', 'unloaded', { source: 'cache' }),
  model('a-file', 'unloaded', { source: 'models_dir' }),
  model('z-preset', 'unloaded', { source: 'preset' }, { args: ['--hf-repo', 'Org/MODEL', '--hf-repo-draft', 'Org/Draft:q8', '--hf-repo'] }),
  model('org/model', 'unloaded', { source: 'cache' }),
  model('a-unknown', 'unloaded'),
  model('z-cache', 'loaded', { source: 'cache' }),
  model('ä-cache', 'sleeping', { source: 'cache' }),
  model('hidden', 'unloaded', { source: 'preset' }, { failed: true, args: ['--hf-repo', 'org/hidden'] }),
  model('org/hidden:q8', 'unloaded', { source: 'cache' }),
  model('A-preset', 'unloaded', { source: 'preset' }, { args: ['--hf-repo', 'org/model:q4', '--hf-repo-draft', 'org/model'] }),
];
const search = (query) => `${hf}/api/models?${new URLSearchParams({ search: query, filter: 'gguf', sort: 'downloads', direction: '-1', limit: '20' })}`;
const details = (id) => `${hf}/api/models/${id.split('/').map(encodeURIComponent).join('/')}?blobs=true`;
const hfResults = [{ id: 'owner/public', downloads: 100 }, { id: 'owner/private' }, { id: 'owner/not-number', downloads: '4' }, { id: 8 }, 'nope', null];
const hfFiles = [
  { rfilename: 'nested/model.Q4_K_M-00001-of-00002.gguf', size: 1258291200 },
  { rfilename: 'nested/model.Q4_K_M-00002-of-00002.GGUF', size: 838860800 },
  { rfilename: 'm-IQ2_XXS.gguf', size: 100 }, { rfilename: 'm-F16.gguf', size: 100 },
  { rfilename: 'm-Q8_0.gguf', size: 100 }, { rfilename: 'm-UD-Q8_0.gguf', size: 100 },
  { rfilename: 'm-BF16.gguf', size: 100 }, { rfilename: 'm-f32.gguf', size: 200 },
  { rfilename: 'm-q5_k_m-00001-of-00002.gguf', size: 400 }, { rfilename: 'm-q5_k_m-00002-of-00002.gguf' },
  { rfilename: 'm-MXFP4.gguf', size: 50 }, { rfilename: 'm-MXFP6_X.gguf', size: 75 },
  { rfilename: 'm-IQ4_KS.gguf' }, { rfilename: 'm-q3_K_ſ.gguf', size: 510 },
  { rfilename: 'mmproj-Q4_K_M.gguf', size: 9999 }, { rfilename: 'mmproj/model-Q4_K_S.gguf', size: 300 },
  { rfilename: 'm-XYZ.gguf', size: 111 }, { rfilename: 'm-Q8.gguf', size: 15 },
  { rfilename: 'm-Q4_0.bin', size: 999 }, { rfilename: 2 }, null,
];

export const cases = [
  c('normalize-proxy', 'normalize', { value: ' HTTPS://Example.test:443/proxy/%C3%A9/v1///?foo=x#bar ' }),
  c('normalize-repeated-v1', 'normalize', { value: '$LLAMA/v1/v1' }),
  c('normalize-invalid', 'normalize', { value: 'this is not a URL' }),
  c('normalize-scheme', 'normalize', { value: 'file:///path' }),
  c('inference-root', 'inference', { value: '$LLAMA/v1///?ignore=yes#fragment' }),
  c('byte-units-and-rounding', 'bytes', { values: [-20, 0, 0.125, 1023, 1024, 1152, 10291.2, 12736, 1024 ** 2, 10.25 * 1024 ** 3, 1024 ** 5, 1e38] }),
  c('catalog-full', 'list', { key: 'fixture-key' }, { [`GET ${ly}/models`]: [list(catalog)] }),
  c('catalog-reload', 'list', { reload: true }, { [`GET ${ly}/models?reload=1`]: [list([failed])] }),
  c('catalog-shape', 'list', {}, { [`GET ${ly}/models`]: [reply({ models: [] })] }),
  c('catalog-not-router', 'list', {}, { [`GET ${ly}/models`]: [list([{ id: 'x', status: 'loaded' }])] }),
  c('catalog-malformed-json', 'list', {}, { [`GET ${ly}/models`]: [{ text: '{"data": [}' }] }),
  c('catalog-refused', 'list', { base: '$GONE' }),
  c('catalog-remote-error', 'list', {}, { [`GET ${ly}/models`]: [reply({ error: { message: 'router says no' } }, { status: 401 })] }),
  c('catalog-http-error', 'list', {}, { [`GET ${ly}/models`]: [status(503)] }),
  c('catalog-error-body-is-not-an-error-object', 'list', {}, { [`GET ${ly}/models`]: [reply({ error: 'plain error' }, { status: 500 })] }),
  c('catalog-timeout-before-headers', 'list', {}, { [`GET ${ly}/models`]: [{ hang: true }] }),
  c('catalog-aborted-in-flight', 'list', {}, { [`GET ${ly}/models`]: [{ abort: true }] }),
  c('catalog-slow-response', 'list', {}, { [`GET ${ly}/models`]: [list([], { delay: 75 })] }),
  c('catalog-cut-off-body', 'list', {}, { [`GET ${ly}/models`]: [{ text: '{"data":', cut: true }] }),
  c('props-autoload', 'props', {}, { [`GET ${ly}/props`]: [reply({ models_autoload: true, chat_template: '' })] }),
  c('props-without-autoload', 'props', { model: loaded.id }, { [`GET ${ly}${props}`]: [reply({ chat_template: 'enable_thinking' })] }),
  c('props-autoload-false', 'props', {}, { [`GET ${ly}/props`]: [reply({ models_autoload: false })] }),
  c('props-missing-and-mistyped', 'props', {}, { [`GET ${ly}/props`]: [reply({ models_autoload: 'false', chat_template: 17 })] }),
  c('props-effort-levels', 'props', { model: loaded.id }, { [`GET ${ly}${props}`]: [reply({ chat_template: '{{ enable_thinking }}', ...effortCaps('none', 3, 'low', null, 'max') })] }),
  c('props-mistyped-effort-levels', 'props', {}, { [`GET ${ly}/props`]: [reply({ chat_template_caps: { reasoning_effort_levels: 'low' } })] }),
  c('props-empty-effort-levels', 'props', {}, { [`GET ${ly}/props`]: [reply(effortCaps())] }),
  c('props-malformed-json', 'props', {}, { [`GET ${ly}/props`]: [{ text: 'not JSON' }] }),
  c('props-cancelled-before-request', 'props', { aborted: true }),
  c('post-load', 'load', { model: 'repo/引号"\\ Q4', key: 'fixture-key' }, { [`POST ${ly}/models/load`]: [status(204)] }),
  c('post-unload-error', 'unload', { model: 'target' }, { [`POST ${ly}/models/unload`]: [reply({ error: { message: 'busy' } }, { status: 409 })] }),
  c('post-download', 'download', { model: 'repo/model:Q4_K_M' }, { [`POST ${ly}/models`]: [reply({ queued: true })] }),
  c('sse-valid-malformed-and-unfinished', 'watch', { key: 'fixture-key' }, { [`GET ${ly}/models/sse`]: [{
    chunks: ['\uFEFF: comment\r', '\ndata: no json\r\n\r\n', 'data: {"event":"orphan"}\n\n', 'id: 12\rdata: {"model":"né",\r', 'data: "event":"ready","data":{"a":1}}\r\r', 'data: {"model":"unfinished","event":"ready"}\n'],
  }] }),
  c('sse-no-body', 'watch', {}, { [`GET ${ly}/models/sse`]: [status(204)] }),
  c('sse-error', 'watch', {}, { [`GET ${ly}/models/sse`]: [status(429)] }),
  c('sse-aborted-in-flight', 'watch', {}, { [`GET ${ly}/models/sse`]: [{ abort: true }] }),
  c('sse-cut-off', 'watch', {}, { [`GET ${ly}/models/sse`]: [{ text: event('loaded', { status: 'loaded' }), cut: true }] }),
  c('wait-unload-catalog', 'unload_wait', { model: 'target' }, { [`POST ${ly}/models/unload`]: [status(204)], [`GET ${ly}/models`]: [list([model('target', 'loaded')]), list([model('target', 'unloaded')])] }),
  c('wait-load-catalog', 'load_wait', { model: 'target' }, { [`GET ${ly}/models/sse`]: [status(503)], [`POST ${ly}/models/load`]: [status(204)], [`GET ${ly}/models`]: [list([model('target', 'loading')]), list([model('target', 'loaded')])] }),
  c('wait-load-by-event', 'load_wait', { model: 'target' }, { [`GET ${ly}/models/sse`]: [{ text: event('ignored', { status: 'unloaded' }) + event('model_status', { progress: { current: 'map_weights', stages: ['parse', null, 'map_weights'], value: 2 } }) + event('status_change', { status: 'loaded' }) }], [`POST ${ly}/models/load`]: [status(204, { afterProgress: true })], [`GET ${ly}/models`]: [list([])] }),
  c('wait-load-failed', 'load_wait', { model: 'target' }, { [`GET ${ly}/models/sse`]: [status(503)], [`POST ${ly}/models/load`]: [status(204)], [`GET ${ly}/models`]: [list([model('target', 'unloaded', {}, { failed: true, exit_code: 17 })])] }),
  c('wait-download-catalog', 'download_wait', { model: 'target' }, { [`GET ${ly}/models/sse`]: [status(503)], [`POST ${ly}/models`]: [status(204)], [`GET ${ly}/models`]: [list([model('target', 'downloading', {}, { progress: { a: { done: 1024, total: 4096 } } })]), list([model('target', 'unloaded')])], [`GET ${ly}/models?reload=1`]: [list([model('target', 'unloaded')])] }),
  c('wait-download-by-event', 'download_wait', { model: 'target' }, { [`GET ${ly}/models/sse`]: [{ text: event('download_progress', { progress: { a: { done: 100, total: 300 }, b: { done: 200, total: 300 }, junk: { done: '10', total: 30 } } }) + event('download_finished', {}) }], [`POST ${ly}/models`]: [status(204, { afterProgress: true })], [`GET ${ly}/models`]: [list([])], [`GET ${ly}/models?reload=1`]: [list([model('target', 'unloaded')])] }),
  c('wait-download-failed', 'download_wait', { model: 'target' }, { [`GET ${ly}/models/sse`]: [{ text: event('download_progress', { a: { done: 0, total: 1 } }) + event('download_failed', { error: { message: 'disk full' } }) }], [`POST ${ly}/models`]: [status(204, { afterProgress: true })] }),
  h('search-query-and-filtering', 'search', { query: "móvil + /~!'()&", token: 'hf-fixture-token' }, { [`GET ${search("móvil + /~!'()&")}`]: [reply(hfResults)] }),
  h('search-empty', 'search', { query: '' }, { [`GET ${search('')}`]: [reply([])] }),
  h('search-invalid-array', 'search', { query: 'x' }, { [`GET ${search('x')}`]: [reply({ models: [] })] }),
  h('search-http-error-string', 'search', { query: 'x' }, { [`GET ${search('x')}`]: [reply({ error: 'token rejected' }, { status: 401 })] }),
  h('search-http-error-without-body', 'search', { query: 'x' }, { [`GET ${search('x')}`]: [status(503)] }),
  h('search-rate-limit-retry-after', 'search', { query: 'x' }, { [`GET ${search('x')}`]: [status(429, { headers: { 'retry-after': '7.5', ratelimit: 'r=0;t=11' } })] }),
  h('search-rate-limit-t-field', 'search', { query: 'x' }, { [`GET ${search('x')}`]: [status(429, { headers: { 'retry-after': 'Wed, 21 Oct 2015 07:28:00 GMT', ratelimit: '"api";r=0;t=11junk' } })] }),
  h('search-rate-limit-no-delay', 'search', { query: 'x' }, { [`GET ${search('x')}`]: [status(429, { headers: { 'retry-after': '0', ratelimit: 'r=0; t=9' } })] }),
  h('search-refused', 'search', { query: 'x', base: '$GONE' }),
  h('search-cancelled', 'search', { query: 'x', aborted: true }),
  h('search-cancelled-in-flight', 'search', { query: 'x' }, { [`GET ${search('x')}`]: [{ abort: true }] }),
  h('details-manual-sharded-quantization', 'details', { model: "móvil/a b+!'()~&%", token: 'hf-fixture-token' }, { [`GET ${details("móvil/a b+!'()~&%")}`]: [reply({ id: 'owner/canonical', gated: 'manual', siblings: hfFiles })] }),
  h('details-auto', 'details', { model: 'owner/repo' }, { [`GET ${details('owner/repo')}`]: [reply({ gated: 'auto', siblings: [{ rfilename: 'x-f16.gguf' }] })] }),
  h('details-public', 'details', { model: 'owner/repo' }, { [`GET ${details('owner/repo')}`]: [reply({ gated: true })] }),
  h('details-array', 'details', { model: 'owner/repo' }, { [`GET ${details('owner/repo')}`]: [reply([])] }),
  h('details-malformed-json', 'details', { model: 'owner/repo' }, { [`GET ${details('owner/repo')}`]: [{ text: '{' }] }),
  h('details-cut-off', 'details', { model: 'owner/repo' }, { [`GET ${details('owner/repo')}`]: [{ text: '{"id":', cut: true }] }),
  h('token-env-priority', 'token', { env: { HF_TOKEN: ' \ufeffhf-env\n', HF_TOKEN_PATH: 'specific' }, files: { specific: 'hf-path' } }),
  h('token-explicit-path', 'token', { env: { HF_TOKEN_PATH: 'specific', HF_HOME: 'hf-home' }, files: { specific: ' hf-path\n', 'hf-home/token': 'hf-home' } }),
  h('token-home-fallback', 'token', { env: { HF_TOKEN_PATH: 'specific', HF_HOME: 'hf-home', XDG_CACHE_HOME: 'xdg-home' }, files: { specific: ' ', 'hf-home/token': 'hf-home', 'xdg-home/huggingface/token': 'hf-xdg' } }),
  h('token-xdg-fallback', 'token', { env: { HF_TOKEN_PATH: 'specific', HF_HOME: 'hf-home', XDG_CACHE_HOME: 'xdg-home' }, files: { 'hf-home/token': ' ', 'xdg-home/huggingface/token': 'hf-xdg' } }),
  h('token-default-fallback', 'token', { env: { HF_TOKEN_PATH: 'specific', HF_HOME: 'hf-home', XDG_CACHE_HOME: 'xdg-home' }, files: { 'xdg-home/huggingface/token': ' ', '.cache/huggingface/token': ' hf-default ' } }),
  h('token-absent', 'token', { env: { HF_TOKEN_PATH: 'hf-home/token', HF_HOME: 'hf-home' }, files: { 'hf-home/token': ' ' } }),
  p('set-catalog-default', 'set', { catalog, base: '$LLAMA/llama' }),
  p('set-catalog-autoload', 'set', { catalog, base: '$LLAMA/llama/v1/', autoload: true }),
  p('set-catalog-model-kinds', 'set', { catalog: kindCatalog, base: '$LLAMA/llama', autoload: true }),
  ...[null, false].map(repo => p(`set-catalog-invalid-preset-repo-${repo}`, 'set', {
    catalog: [model('invalid', 'loaded', { source: 'preset' }, { args: ['--hf-repo', repo] })], base: '$LLAMA/llama',
  })),
  p('auth-check-no-default', 'check'),
  p('auth-check-env', 'check', { envUrl: '$LLAMA/v1' }),
  p('auth-check-credential', 'check', { credential }),
  p('auth-resolve-credential-over-env', 'resolve', { credential, envUrl: '$LLAMA/other', envKey: 'fixture-env-key' }),
  p('auth-resolve-env-and-sentinel', 'resolve', { envUrl: ' $LLAMA/v1#x ' }),
  p('auth-resolve-env-key', 'resolve', { envUrl: '$LLAMA', envKey: 'fixture-env-key' }),
  p('auth-resolve-empty-key-kept', 'resolve', { credential: { ...credential, key: '' }, envKey: 'fixture-env-key' }),
  p('auth-resolve-invalid', 'resolve', { envUrl: 'ftp://example.test' }),
  p('login-default', 'login', { enteredUrl: '', enteredKey: '' }, { 'GET /models': [list([])] }),
  p('login-explicit', 'login', { enteredUrl: ' $LLAMA/router/v1 ', envUrl: '$LLAMA/unused', enteredKey: ' fixture-login ' }, { [`GET ${router}/models`]: [list([loaded])] }),
  p('login-env-and-no-key', 'login', { enteredUrl: ' ', envUrl: '$LLAMA/router/v1', enteredKey: ' ' }, { [`GET ${router}/models`]: [list([])] }),
  p('login-not-router', 'login', { enteredUrl: '$LLAMA/router', enteredKey: '' }, { [`GET ${router}/models`]: [list([{ id: 'raw', status: 'loaded' }])] }),
  p('refresh-props-autoload-and-cache', 'refresh', { credential, stored }, routerRoutes(reply({ models_autoload: true }))),
  p('refresh-props-autoload-off', 'refresh', { credential, stored }, routerRoutes(reply({ models_autoload: false }), reply({ chat_template: 'enable tools only' }))),
  p('refresh-router-props-unavailable', 'refresh', { credential }, routerRoutes(status(404))),
  p('refresh-loaded-props-error', 'refresh', { credential, stored }, routerRoutes(reply({ models_autoload: true }), reply({ error: { message: 'model props error' } }, { status: 500, afterRequests: true }))),
  p('refresh-skips-router-props-without-unloaded', 'refresh', { credential }, {
    ...routerList([sleeping, decision]), [`GET ${router}${modelProps(sleeping)}`]: [reply(effortCaps('low', 'xhigh'))],
  }),
  p('refresh-effort-levels', 'refresh', { credential, requestLevels: ['off', 'low', 'medium', 'xhigh', 'max'] }, thinkingRoutes({ chat_template: '{{ enable_thinking }}', ...effortCaps('max', 'none', 'xhigh', 'low', 'unrecognized') })),
  p('refresh-effort-levels-without-none', 'refresh', { credential, requestLevels: ['off', 'medium'] }, thinkingRoutes(effortCaps('medium'))),
  p('refresh-toggle-only-template', 'refresh', { credential, requestLevels: ['off', 'medium'] }, thinkingRoutes({ chat_template: '{{ enable_thinking }}' })),
  p('refresh-no-thinking-template', 'refresh', { credential, requestLevels: ['off', 'medium'] }, thinkingRoutes({ chat_template: 'enable tools only', ...effortCaps('none', 'unknown') })),
  p('refresh-unloaded-retains-thinking', 'refresh', { credential, refreshes: 2, requestLevels: ['off', 'xhigh'] }, {
    [`GET ${router}/models`]: [list([loaded]), list([model(loaded.id, 'unloaded')])],
    [`GET ${router}${props}`]: [reply(effortCaps('none', 'medium', 'xhigh'))],
    [`GET ${router}/props`]: [reply({ models_autoload: true })],
  }),
  p('refresh-live-props-replace-cached-thinking', 'refresh', { credential, refreshes: 2, requestLevels: ['off', 'medium'] }, {
    ...thinkingRoutes(effortCaps('none', 'low'), {}), [`GET ${router}/models`]: [list([loaded]), list([sleeping, loaded])],
    [`GET ${router}${modelProps(sleeping)}`]: [reply({ chat_template: '{{ enable_thinking }}' })],
  }),
  p('refresh-cached-thinking-keeps-only-thinking-fields', 'refresh', { credential, stored: [{
    ...stored[0], reasoning: true, thinkingLevelMap: { high: 'high' },
    compat: { supportsReasoningEffort: true, thinkingFormat: 'qwen', supportsStore: true },
  }] }, { ...routerList([preset]), [`GET ${router}/props`]: [reply({ models_autoload: true })] }),
  ...[true, false].map(models_autoload => p(`refresh-non-preset-autoload-${models_autoload}`, 'refresh', { credential }, {
    [`GET ${router}/models`]: [list([nonPreset, failedNonPreset])],
    [`GET ${router}/props`]: [reply({ models_autoload })],
  })),
  p('refresh-offline-restores', 'refresh', { credential, stored, offline: true }),
  p('refresh-offline-with-environment', 'refresh', { envUrl: '$LLAMA/router', envKey: 'env-key', stored, offline: true }),
  p('refresh-rejected-publication', 'refresh', { credential, stored, rejectRestore: true }),
  p('refresh-already-aborted', 'refresh', { credential, stored, aborted: true }),
  p('refresh-missing-stored-url', 'refresh', { credential: { type: 'api_key' }, envUrl: '$LLAMA/router' }, routerList()),
  p('refresh-without-credential', 'refresh', { envUrl: ' $LLAMA/router/v1 ' }, thinkingRoutes({})),
  p('refresh-env-only-with-key', 'refresh', { envUrl: '$LLAMA/router', envKey: 'env-key' }, thinkingRoutes({})),
  p('refresh-env-key-without-url', 'refresh', { envKey: 'env-key' }),
  p('refresh-stored-only', 'refresh', { credential }, thinkingRoutes({})),
  p('refresh-stored-over-environment', 'refresh', { credential, envUrl: '$LLAMA/wrong', envKey: 'env-key' }, thinkingRoutes({})),
  p('refresh-env-url-with-stored-key', 'refresh', { credential: { type: 'api_key', key: credential.key }, envUrl: '$LLAMA/router', envKey: 'env-key' }, routerList()),
  p('refresh-stored-url-with-env-key', 'refresh', { credential: { type: 'api_key', env: credential.env }, envKey: 'env-key' }, routerList()),
  p('refresh-empty-stored-key-over-env-key', 'refresh', { credential: { ...credential, key: '' }, envKey: 'env-key' }, routerList()),
  p('refresh-non-api-key', 'refresh', { credential: { ...credential, type: 'oauth' } }),
  p('refresh-non-api-key-with-environment', 'refresh', { credential: { ...credential, type: 'oauth', env: { LLAMA_BASE_URL: '$LLAMA/wrong' } }, envKey: 'env-key', envUrl: '$LLAMA/router' }, routerList()),
  p('refresh-refused', 'refresh', { credential: { type: 'api_key', env: { LLAMA_BASE_URL: '$GONE' } }, stored }),
];
