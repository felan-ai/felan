import { readdirSync } from 'node:fs';

const pnpm = new URL('../../../../node_modules/.pnpm/', import.meta.url);
const packageDir = readdirSync(pnpm).find((name) =>
  /^@earendil-works\+pi-ai@1\.7\.0(?:_|$)/.test(name),
);
if (!packageDir) throw new Error('Pi AI 1.7.0 is not installed');

const oauth = (provider) => import(new URL(
  `${packageDir}/node_modules/@earendil-works/pi-ai/dist/auth/oauth/${provider}.js`, pnpm,
));
const [
  { githubCopilotOAuth },
  { kimiCodingOAuth },
  { metaOAuth },
] = await Promise.all(['github-copilot', 'kimi-coding', 'meta'].map(oauth));

function deviceCase(provider, flow, operation, responses, extra = {}) {
  return {
    provider,
    operation,
    flow,
    respond(_request, index) {
      if (index >= responses.length) throw new Error(`Unexpected ${provider} ${operation} request ${index}`);
      return responses[index];
    },
    answer() {
      throw new Error(`Unexpected ${provider} ${operation} prompt`);
    },
    ...extra,
  };
}

const copilotDevice = {
  device_code: 'copilot-device+/=',
  user_code: 'COPI-LOT1',
  verification_uri: 'https://login.example.test/copilot path',
  interval: 0.25,
  expires_in: 600,
};
const copilotOAuthToken = { access_token: 'fixture-github-token' };
const copilotProxyToken = {
  token: 'tid=fixture;proxy-ep=proxy.individual.githubcopilot.com;exp=1700003600',
  expires_at: 1700003600,
};
const copilotEnterpriseToken = { token: 'fixture-enterprise-token', expires_at: 1700007200 };
const copilotCredential = {
  type: 'oauth',
  refresh: 'fixture-github-refresh',
  access: 'fixture-old-copilot-token',
  expires: 0,
};

const kimiDevice = {
  device_code: 'kimi-device+/=',
  user_code: 'KIMI-0001',
  verification_uri: 'https://login.example.test/kimi',
  verification_uri_complete: 'https://login.example.test/kimi?user_code=KIMI-0001',
  interval: 0,
  expires_in: -1,
};
const kimiToken = { access_token: 'fixture-kimi-access', refresh_token: 'fixture-kimi-refresh', expires_in: 3600.25 };
const kimiCredential = { type: 'oauth', refresh: 'fixture-old-kimi-refresh+/=', access: 'fixture-old-kimi-access', expires: 0 };

const metaDevice = {
  device_code: 'meta-device+/=',
  user_code: 'META-0001',
  verification_uri: 'https://login.example.test/meta path',
  verification_uri_complete: 'file:///untrusted',
};
const metaIdentity = { access_token: 'fixture-meta-identity' };
const metaCredential = { type: 'oauth', refresh: 'fixture-meta-identity', access: 'fixture-old-meta-key', expires: 0 };

export default [
  deviceCase('github-copilot', githubCopilotOAuth, 'login', [
    copilotDevice,
    { error: 'authorization_pending' },
    { error: 'slow_down', interval: 1 },
    copilotOAuthToken,
    copilotProxyToken,
    { status: 429, headers: { 'Retry-After': 'Tue, 14 Nov 2023 22:13:21 GMT' }, json: { error: 'retry' } },
    {
      data: [
        { id: 'existing-fixture-model', model_picker_enabled: false, policy: { state: 'enabled' } },
        { id: 'existing-fixture-model', model_picker_enabled: false, policy: { state: 'enabled' } },
        { id: 'fixture-classifier', capabilities: { type: 'decisions' }, policy: { state: 'enabled' } },
        { id: 'disabled-classifier', capabilities: { type: 'decisions' }, policy: { state: 'disabled' } },
        { id: 'no-tools', capabilities: { supports: { tool_calls: false } }, policy: { state: 'enabled' } },
        { id: 'claude-sonnet-5', policy: { state: 'unconfigured' } },
        { id: 'gpt-6-sol', policy: { state: 'unconfigured' } },
        { id: 'gpt-6.1-sol', policy: { state: 'unconfigured' } },
        { id: 'not-in-catalog', policy: { state: 'unconfigured' } },
      ],
    },
    { state: 'enabled' },
    { status: 429, headers: { 'Retry-After': '8' }, json: { error: 'stop policy updates' } },
  ], { name: 'Copilot individual login with catalog retry and policy fallback', answer: () => '  ' }),
  deviceCase('github-copilot', githubCopilotOAuth, 'login', [
    { ...copilotDevice, interval: undefined },
    copilotOAuthToken,
    copilotEnterpriseToken,
    {
      data: [
        { id: 'not-a-picker-model', policy: { state: 'enabled' } },
        { id: 'picker-model', model_picker_enabled: true },
        { id: 'gpt-6-sol', model_picker_enabled: true, policy: { state: 'unconfigured' } },
      ],
    },
    { status: 403, json: { error: 'policy update forbidden' } },
  ], { name: 'Copilot enterprise login with picker policies', answer: () => '  https://Enterprise.Example.Test:8443/path  ' }),
  deviceCase('github-copilot', githubCopilotOAuth, 'refresh', [
    copilotEnterpriseToken,
    { data: [{ id: 'picker-model', model_picker_enabled: true }, { id: 'picker-model', model_picker_enabled: true }] },
  ], { name: 'Copilot enterprise refresh preserves catalog duplicates', credential: { ...copilotCredential, enterpriseUrl: 'HTTPS://Enterprise.Example.Test/a' } }),

  deviceCase('kimi-coding', kimiCodingOAuth, 'login', [
    kimiDevice,
    { status: 400, json: { error: 'authorization_pending' } },
    { status: 400, json: { error: 'slow_down', interval: 1 } },
    kimiToken,
  ], { name: 'Kimi login with host override, default interval and slow down', options: { env: { KIMI_CODE_OAUTH_HOST: 'https://kimi.example.test///', KIMI_OAUTH_HOST: 'https://ignored.example.test' } } }),
  deviceCase('kimi-coding', kimiCodingOAuth, 'refresh', [
    { status: 429, json: { error: 'retry_later' } },
    { status: 503, json: { error: 'unavailable' } },
    kimiToken,
  ], { name: 'Kimi refresh after rate limiting and server error', credential: kimiCredential }),

  deviceCase('meta', metaOAuth, 'login', [
    metaDevice,
    { status: 400, json: { error: 'authorization_pending' } },
    { status: 400, json: { error: 'slow_down', interval: 1 } },
    metaIdentity,
    { api_key: 'fixture-meta-key' },
  ], { name: 'Meta login falls back to trusted verification URL and mints key' }),
  deviceCase('meta', metaOAuth, 'refresh', [
    { api_key: 'fixture-new-meta-key' },
  ], { name: 'Meta refresh mints a key with stored identity token', credential: metaCredential }),
];

export const failureCases = [
  deviceCase('github-copilot', githubCopilotOAuth, 'refresh', [
    copilotProxyToken,
    { status: 429, headers: { 'Retry-After': '0' }, json: { error: 'catalog rate limited' } },
  ], { name: 'Copilot refresh does not retry catalog rate limiting', credential: copilotCredential }),
  deviceCase('github-copilot', githubCopilotOAuth, 'login', [
    { ...copilotDevice, verification_uri: 'file:///untrusted' },
  ], { name: 'Copilot rejects non-HTTP verification URL', answer: () => '' }),

  deviceCase('kimi-coding', kimiCodingOAuth, 'login', [
    kimiDevice,
    { status: 400, json: { error: 'expired_token' } },
  ], { name: 'Kimi login reports expired device authorization' }),
  deviceCase('kimi-coding', kimiCodingOAuth, 'refresh', [
    { status: 400, json: { error: 'invalid_grant', error_description: 'fixture grant expired' } },
  ], { name: 'Kimi refresh reports invalid grant without retrying', credential: kimiCredential }),
  deviceCase('kimi-coding', kimiCodingOAuth, 'refresh', [
    { access_token: 'fixture-no-refresh', expires_in: 3600 },
  ], { name: 'Kimi refresh rejects token response missing a refresh token', credential: kimiCredential }),

  deviceCase('meta', metaOAuth, 'login', [
    { ...metaDevice, interval: 1, expires_in: 60, verification_uri_complete: 'https://login.example.test/meta/complete' },
    { status: 400, json: { error: 'access_denied' } },
  ], { name: 'Meta login reports denial' }),
  deviceCase('meta', metaOAuth, 'refresh', [
    { action_url: 'https://login.example.test/setup path' },
  ], { name: 'Meta refresh reports setup URL when mint returns no key', credential: metaCredential }),
  deviceCase('meta', metaOAuth, 'refresh', [
    { status: 403, json: { error_description: '  ', detail: '  fixture identity expired  ', error: 'forbidden' } },
  ], { name: 'Meta refresh reports expired identity and useful details', credential: metaCredential }),
];
