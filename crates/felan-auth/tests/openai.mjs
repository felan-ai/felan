const oauth = '../../../original/packages/agent-core/node_modules/@earendil-works/pi-ai/dist/auth/oauth/';
const [{ anthropicOAuth }, { openaiCodexOAuth }, { openaiChatGPTOAuth }] = await Promise.all([
  import(`${oauth}anthropic.js`),
  import(`${oauth}openai-codex.js`),
  import(`${oauth}openai-chatgpt.js`),
]);

const flows = { anthropic: anthropicOAuth, 'openai-codex': openaiCodexOAuth, openai: openaiChatGPTOAuth };

function fixture(name, provider, operation, responses, extra = {}) {
  return {
    name,
    provider,
    operation,
    flow: flows[provider],
    respond(_request, index) {
      if (index >= responses.length) throw new Error(`Unexpected request ${index} in ${name}`);
      return responses[index];
    },
    answer({ type }) { throw new Error(`Unexpected ${type} prompt in ${name}`); },
    ...extra,
  };
}

function authorize(events) {
  return new URL(events.find(({ type }) => type === 'auth_url').url).searchParams;
}

function browserAnswer(code, extra = {}) {
  return ({ type, placeholder }, events) => {
    if (type === 'select') return 'browser';
    const url = new URL(placeholder);
    url.search = new URLSearchParams({ code, state: authorize(events).get('state'), ...extra });
    return `  ${url.href}  `;
  };
}

const oldCredential = { type: 'oauth', access: 'fixture-old-access', refresh: 'fixture-old-refresh+ /&=', expires: 0 };
const anthropicToken = { access_token: 'fixture-anthropic-access', refresh_token: 'fixture-anthropic-refresh', expires_in: 3600.25 };
const claims = { 'https://api.openai.com/auth': { chatgpt_account_id: 'fixture-account' } };
const codexToken = {
  access_token: `fixture.${Buffer.from(JSON.stringify(claims)).toString('base64').replace(/=+$/, '')}.signature`,
  refresh_token: 'fixture-codex-refresh',
  expires_in: 3600,
};
const codexDevice = { device_auth_id: 'fixture-device+/=', user_code: 'TEST-CODE', interval: ' 0.25 ' };
const codexDeviceAnswer = () => 'device_code';
const codexCredential = { ...oldCredential, accountId: 'fixture-previous-account' };

const chatgptOptions = { deviceId: 'ABCDEF12-3456-7890-ABCD-EF1234567890', agentName: 'Fixture Agent + ß' };
const issuedClient = 'fixture-issued+&=';
const chatgptCredential = { ...oldCredential, clientId: issuedClient, scopes: ['chatgpt.tokens.use.direct'] };
const chatgptToken = {
  access_token: 'fixture-chatgpt-access',
  refresh_token: 'fixture-chatgpt-refresh',
  id_token: 'fixture-chatgpt-id-token',
  scope: '  chatgpt.tokens.use.direct\u00a0openid\tprofile\nopenid ',
  expires_in: 3600,
};
const chatgptBrowser = browserAnswer('fixture-chatgpt-code +/=', { client_id: ` ${issuedClient} ` });

export default [
  fixture('Anthropic copy code login', 'anthropic', 'login', [anthropicToken], {
    answer({ type }, events) {
      if (type === 'select') return 'copy_code';
      return `\uFEFFfixture-copy-code#${authorize(events).get('state')}#ignored `;
    },
  }),
  fixture('Anthropic browser login with manual callback', 'anthropic', 'login', [anthropicToken], {
    answer: browserAnswer('fixture-anthropic-code +/='),
  }),
  fixture('Anthropic refresh', 'anthropic', 'refresh', [{ ...anthropicToken, expires_in: ' 3600.25 ' }], {
    credential: oldCredential,
  }),

  fixture('Codex device login with pending and slow down', 'openai-codex', 'login', [
    codexDevice,
    { status: 403, json: {} },
    { status: 429, json: { error: { code: 'slow_down' } } },
    { authorization_code: 'fixture-device-code +/=', code_verifier: 'fixture-device-verifier/+ ' },
    codexToken,
  ], { answer: codexDeviceAnswer }),
  fixture('Codex browser login with manual callback', 'openai-codex', 'login', [codexToken], {
    options: { agentName: 'Fixture + ß' },
    answer: browserAnswer('fixture-browser-code +/='),
  }),
  fixture('Codex refresh extracts account claim from unpadded JWT', 'openai-codex', 'refresh', [codexToken], {
    credential: codexCredential,
  }),

  fixture('ChatGPT login with issued client ID', 'openai', 'login', [chatgptToken], {
    options: chatgptOptions,
    answer: chatgptBrowser,
  }),
  fixture('ChatGPT refresh does not require ID token', 'openai', 'refresh', [{ ...chatgptToken, id_token: undefined }], {
    credential: chatgptCredential,
  }),
];

export const failureCases = [
  fixture('Anthropic copy code rejects stale state', 'anthropic', 'login', [], {
    answer: ({ type }) => type === 'select' ? 'copy_code' : 'fixture-code#stale-state',
  }),
  fixture('Anthropic rejects unknown login method', 'anthropic', 'login', [], {
    answer: () => 'unknown',
  }),
  fixture('Codex device login reports unavailable endpoint', 'openai-codex', 'login', [
    { status: 404, json: {} },
  ], { answer: codexDeviceAnswer }),
  fixture('Codex refresh rejects token without account claim', 'openai-codex', 'refresh', [
    { ...codexToken, access_token: 'fixture.e30.signature' },
  ], { credential: codexCredential }),
  fixture('Codex browser login rejects stale state', 'openai-codex', 'login', [], {
    answer: browserAnswer('fixture-browser-code', { state: 'stale-state' }),
  }),
  fixture('ChatGPT login requires a device UUID', 'openai', 'login', [], {
    options: { deviceId: 'not-a-uuid' },
  }),
  fixture('ChatGPT login rejects callback on another origin', 'openai', 'login', [], {
    options: chatgptOptions,
    answer: () => 'http://localhost:1455/auth/callback?code=fixture-code',
  }),
  fixture('ChatGPT login requires the issued client ID', 'openai', 'login', [], {
    options: chatgptOptions,
    answer: browserAnswer('fixture-code', { client_id: ' ' }),
  }),
  fixture('ChatGPT exchange requires an ID token', 'openai', 'login', [
    { ...chatgptToken, id_token: ' ' },
  ], { options: chatgptOptions, answer: chatgptBrowser }),
  fixture('ChatGPT refresh requires the direct token scope', 'openai', 'refresh', [
    { ...chatgptToken, scope: 'openid profile' },
  ], { credential: chatgptCredential }),
  fixture('ChatGPT refresh requires a stored client ID', 'openai', 'refresh', [], {
    credential: oldCredential,
  }),
];
