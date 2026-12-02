import assert from 'node:assert/strict';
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
  { openRouterOAuth },
  { createRadiusOAuth },
  { xaiOAuth },
] = await Promise.all(['openrouter', 'radius', 'xai'].map(oauth));

const radiusOptions = { gateway: 'Fixture-Gateway.Example.Test:8443/path///', name: 'Fixture Radius' };
const radius = createRadiusOAuth(radiusOptions);

function fixture(provider, operation, flow, responses, extra = {}) {
  return {
    provider,
    operation,
    flow,
    respond(_request, index) {
      assert.ok(index < responses.length, `Unexpected ${provider} ${operation} request ${index}`);
      return responses[index];
    },
    answer() {
      throw new Error(`Unexpected ${provider} ${operation} prompt`);
    },
    ...extra,
  };
}

const openRouterCredential = {
  type: 'oauth', access: 'fixture-openrouter-key', refresh: '', expires: Number.MAX_SAFE_INTEGER,
};
const xaiDevice = {
  device_code: 'fixture-xai-code+/=',
  user_code: 'XAI-0001',
  verification_uri: 'https://login.example.test/xai path',
  verification_uri_complete: 'https://login.example.test/xai path?user_code=XAI-0001',
  interval: 0.125,
  expires_in: 60,
};
const xaiCredential = {
  type: 'oauth', access: 'fixture-old-xai-access', refresh: 'fixture-old-xai-refresh+/=', expires: 0,
};
const radiusDevice = {
  device_code: 'fixture-radius-code+/=',
  user_code: 'RAD-0001',
  verification_uri: 'http://login.example.test/radius path',
  interval: 0.125,
  expires_in: 60,
};
const radiusCredential = {
  type: 'oauth', access: 'fixture-old-radius-access', refresh: 'fixture-old-radius-refresh+/=', expires: 0, scope: 'old',
};
const radiusTokens = {
  access_token: 'fixture-radius-access', refresh_token: 'fixture-radius-refresh', expires_in: 600.25,
};
const pending = { status: 400, json: { error: 'authorization_pending' } };

export default [
  fixture('openrouter', 'login', openRouterOAuth, [{ key: 'fixture-openrouter-key' }], {
    name: 'OpenRouter login with a manually pasted loopback URL',
    answer(prompt) {
      const uri = new URL(prompt.placeholder);
      uri.searchParams.set('code', 'fixture-openrouter-code+/=');
      return `  ${uri.href}  `;
    },
  }),
  fixture('openrouter', 'login', openRouterOAuth, [{ key: 'fixture-openrouter-key' }], {
    name: 'OpenRouter browser login with an ephemeral loopback callback',
    // Let the browser callback win the race against the manual prompt.
    answer: () => new Promise(() => {}),
    callback(event) {
      const authorize = new URL(event.url);
      const uri = new URL(authorize.searchParams.get('callback_url'));
      uri.searchParams.set('code', 'fixture-openrouter-browser-code+/=');
      return uri.href;
    },
  }),
  fixture('openrouter', 'refresh', openRouterOAuth, [], {
    name: 'OpenRouter refresh keeps the permanent credential', credential: openRouterCredential,
  }),
  fixture('xai', 'login', xaiOAuth, [
    xaiDevice,
    pending,
    { status: 429, json: { error: 'slow_down', interval: 0.5 } },
    { access_token: 'fixture-xai-access', refresh_token: 'fixture-xai-refresh', expires_in: 3600.25 },
  ], { name: 'xAI device login with a complete URL and server poll interval' }),
  fixture('xai', 'refresh', xaiOAuth, [{ access_token: 'fixture-new-xai-access' }], {
    name: 'xAI refresh keeps the previous token and uses the default expiry', credential: xaiCredential,
  }),
  fixture('radius', 'login', radius, [
    radiusDevice,
    pending,
    { ...radiusTokens, scope: 'gateway offline_access' },
  ], { name: 'Radius device login on a configured gateway', options: radiusOptions, answer: () => 'device-code' }),
  fixture('radius', 'login', radius, [
    { authorizationEndpoint: 'https://login.example.test/radius/authorize?discard=old#fixture' },
    radiusTokens,
  ], {
    name: 'Radius browser login with discovery, PKCE and state',
    options: radiusOptions,
    answer: () => 'browser',
    callback(event) {
      const authorize = new URL(event.url);
      const callback = new URL(authorize.searchParams.get('redirect_uri'));
      const state = authorize.searchParams.get('state');
      assert.ok(state);
      callback.searchParams.set('state', state);
      callback.searchParams.set('code', 'fixture-radius-browser-code+/=');
      return callback.href;
    },
  }),
  fixture('radius', 'refresh', createRadiusOAuth({ gateway: 'https://radius.pi.dev', name: 'Radius' }), [
    { ...radiusTokens, scope: 'gateway' },
  ], { name: 'Radius refresh rotates credentials on the default gateway', credential: radiusCredential }),
];

export const failureCases = [
  fixture('openrouter', 'login', openRouterOAuth, [
    { status: 400, json: { error: { message: 'fixture code expired' } } },
  ], { name: 'OpenRouter reports a nested exchange error', answer: () => '?code=fixture-test%2B' }),
  fixture('openrouter', 'login', openRouterOAuth, [], {
    name: 'OpenRouter rejects manual URL without a code', answer: () => 'http://browser.example.test/return?error=denied',
  }),
  fixture('xai', 'login', xaiOAuth, [{ ...xaiDevice, verification_uri_complete: 'file:///untrusted' }], {
    name: 'xAI refuses an untrusted complete verification URI',
  }),
  fixture('xai', 'login', xaiOAuth, [
    { ...xaiDevice, interval: 1 },
    { status: 403, json: { error: 'authorization_denied' } },
  ], { name: 'xAI device login reports authorization denial' }),
  fixture('xai', 'refresh', xaiOAuth, [
    { status: 400, json: { error: 'invalid_grant', error_description: 'fixture refresh expired' } },
  ], { name: 'xAI refresh reports the OAuth error and description', credential: xaiCredential }),
  fixture('radius', 'login', radius, [{ authorizationEndpoint: 'file:///untrusted' }], {
    name: 'Radius rejects non-HTTP discovery endpoint', options: radiusOptions, answer: () => 'browser',
  }),
  fixture('radius', 'login', radius, [
    { ...radiusDevice, interval: undefined },
    { status: 403, json: { error: 'access_denied' } },
  ], { name: 'Radius device login reports authorization denial', options: radiusOptions, answer: () => 'device-code' }),
  fixture('radius', 'refresh', radius, [
    { status: 400, json: { error: 'invalid_grant', error_description: 'fixture refresh expired' } },
  ], { name: 'Radius refresh reports the OAuth error and description', options: radiusOptions, credential: radiusCredential }),
];
