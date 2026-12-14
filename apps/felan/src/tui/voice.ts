import { isKeyRelease, isKeyRepeat, isKittyProtocolActive, matchesKey, parseKey, type AutocompleteItem, type KeyId } from '@earendil-works/pi-tui';
import type { VoiceConfig, VoiceModel } from '@felan-ai/session-protocol';
import { defaultVoiceKey, PENDING_UPDATES_NOTICE, voiceKeyLabel, voiceSettingsFromConfig, type VoiceEngineHandle, type VoiceStatus } from '../voice/contracts.js';
import { connectVoiceControl, ensureVoiceEngine, type RemoteVoiceEngine } from '../voice/control/index.js';
import { resolveVoiceSettings } from '../voice/settings.js';
import { DISABLE_FOCUS_REPORTING, ENABLE_FOCUS_REPORTING, terminalFocus } from '../voice/terminal-focus.js';
import type { TuiSessionController } from './controller.js';
import type { TuiDialogHost } from './dialogs.js';
import { isClientKey } from './keybindings.js';

const unsupported = 'This Felan daemon has no voice support. Update Felan.';
const functionKeys = ['f8', 'f9', 'f10', 'f12'];
const NATIVE_RESTART_MS = 30_000;
const modelRef = (model: VoiceModel) => `${model.provider}/${model.id}`;

export function voiceCompletions(prefix: string): AutocompleteItem[] {
  return ['setup', 'stop'].filter(value => value.startsWith(prefix)).map(value => ({ value, label: value }));
}

function parseVoiceKey(value: string): KeyId | 'right-option' | undefined {
  const key = value.trim().toLowerCase();
  if (key === 'right-option') return process.platform === 'darwin' ? key : undefined;
  // A voice shortcut must not open the mic during ordinary typing or take away the way back to /voice setup.
  if (/^(?:shift\+)?(?:.|space)$/u.test(key) || ['enter', 'return', 'escape', 'esc', 'ctrl+m', 'ctrl+['].includes(key)) return;
  return isClientKey(key) ? key : undefined;
}

function keyIdentity(data: string): string | undefined {
  return parseKey(data)?.replace(/^(?:(?:ctrl|shift|alt|super)\+)*/u, '');
}

function statusSegment(status: VoiceStatus): string {
  // The TUI already shows its sessions, so only key notices such as a missing permission belong in its footer.
  if (status.notice && status.notice !== PENDING_UPDATES_NOTICE) return status.notice;
  if (status.phase === 'off') return '';
  return `voice · ${status.phase === 'listening' && status.mode === 'push-to-talk' ? 'push to talk' : status.phase}`;
}

type HeldVoiceKey = { key: KeyId; identity: string | undefined; engine?: VoiceEngineHandle };

export interface TerminalVoiceControl {
  connect?: typeof connectVoiceControl;
  ensure?: typeof ensureVoiceEngine;
  /** `felan voice` arguments that select this client's daemon. */
  args?: readonly string[];
}

export class TerminalVoice {
  private readonly connectControl;
  private readonly ensureEngine;
  private readonly engineArgs;
  private engine: RemoteVoiceEngine | undefined;
  private connecting: Promise<RemoteVoiceEngine | undefined> | undefined;
  private ensuring: Promise<RemoteVoiceEngine | undefined> | undefined;
  private readingConfig: Promise<VoiceConfig | undefined> | undefined;
  private config: VoiceConfig | undefined;
  private readonly unsubscribeController;
  private unsubscribeStatus: (() => void) | undefined;
  private focusedSession: string | undefined;
  private held: HeldVoiceKey | undefined;
  private keyEvents = Promise.resolve();
  private closed = false;
  private statusError: string | undefined;
  private nativeStartedAt = -Infinity;
  private segment = '';

  constructor(private readonly controller: TuiSessionController, private readonly agentDir: string,
    private readonly requestRender: () => void, private readonly writeTerminal: (data: string) => void, control: TerminalVoiceControl = {}) {
    this.connectControl = control.connect ?? connectVoiceControl;
    this.ensureEngine = control.ensure ?? ensureVoiceEngine;
    this.engineArgs = control.args ?? [];
    this.unsubscribeController = controller.subscribe(() => this.focusSession());
  }

  get statusText(): string { return this.segment; }
  private get key(): KeyId | 'right-option' {
    return parseVoiceKey(this.config?.key ?? this.engine?.status().settings?.key ?? '') ?? defaultVoiceKey();
  }
  private get supported(): boolean { return this.controller.client.capabilities?.operations.includes('host.voice.models') === true; }

  async connect(): Promise<void> {
    await this.connectExisting().catch(() => undefined);
    this.focusSession();
  }

  async loadConfig(): Promise<void> {
    if (this.supported) await this.readConfig().catch(() => undefined);
    this.keepNativeKey();
  }

  async submit(dialogs: TuiDialogHost, argument: string): Promise<boolean> {
    if (argument === 'stop') {
      const engine = await this.connectExisting();
      if (this.closed) return false;
      if (!engine || engine.status().phase === 'off' && engine.status().mode === 'idle') {
        this.controller.setNotice('No voice call is running.'); return false;
      }
      engine.dispatch({ type: 'call.end' }); return true;
    }
    if (argument && argument !== 'setup') { this.controller.setNotice('Usage: /voice [setup|stop]'); return false; }
    if (!this.supported) { this.controller.setNotice(unsupported); return false; }
    if (argument === 'setup') return this.setup(dialogs);
    const config = await this.readConfig();
    if (!config || this.closed || !await this.usable(config)) return false;
    if (!this.controller.sessionId) { this.controller.setNotice('No session is attached. Use /new or /sessions.'); return false; }
    const engine = await this.ensure();
    if (!engine || this.closed) return false;
    this.focusSession(true);
    engine.dispatch({ type: 'call.start' });
    return true;
  }

  handleFocus(focused: boolean): void {
    if (!this.closed) this.engine?.dispatch({ type: 'window', focused });
  }

  handleInput(data: string, allowPress: boolean): boolean {
    if (terminalFocus(data) !== undefined) return true;
    if (this.closed) return false;
    const held = this.held;
    const key = this.key;
    if (isKeyRelease(data)) {
      if (held && (matchesKey(data, held.key) || held.identity !== undefined && keyIdentity(data) === held.identity)) {
        this.held = undefined;
        this.queueKeyEvent(() => { held.engine?.dispatch({ type: 'key', action: 'up' }); });
        return true;
      }
      return allowPress && key !== 'right-option' && matchesKey(data, key);
    }
    if (!allowPress || key === 'right-option' || !matchesKey(data, key)) return false;
    if (isKeyRepeat(data) || held) return true;
    if (isKittyProtocolActive()) {
      const press: HeldVoiceKey = { key, identity: keyIdentity(data) };
      this.held = press;
      this.queueKeyEvent(async () => {
        const engine = await this.sendPress(key, 'down');
        if (engine) press.engine = engine;
      });
    } else this.queueKeyEvent(async () => { await this.sendPress(key, 'tap'); });
    return true;
  }

  async close(): Promise<void> {
    this.closed = true;
    this.unsubscribeController(); this.unsubscribeStatus?.();
    const engine = this.engine; this.engine = undefined; this.segment = '';
    if (engine) {
      try { this.writeTerminal(DISABLE_FOCUS_REPORTING); } finally { await engine.close(); }
    }
  }

  private async setup(dialogs: TuiDialogHost): Promise<boolean> {
    const response = await this.controller.perform('host.voice.models', {});
    if (response.outcome !== 'accepted') return false;
    const { models } = response.result;
    if (!models.length) { this.controller.setNotice('No voice models are available.'); return false; }
    const current = await this.readConfig();
    if (!current || this.closed) return false;
    let selected = current.model;
    let model: VoiceModel | undefined;
    const choices = models.map(candidate => ({ value: modelRef(candidate), label: `${candidate.label} · ${candidate.id} — ${candidate.login} · ${candidate.available ? 'signed in' : 'not signed in'} · ${candidate.billing === 'plan' ? 'plan usage' : 'API billing'}`,
      ...(candidate.reason ? { description: candidate.reason } : {}) }));
    while (!this.closed) {
      selected = await dialogs.select('Voice setup', choices, selected ? { initialValue: selected } : {});
      model = models.find(candidate => modelRef(candidate) === selected);
      if (!model) return false;
      if (model.available) break;
      this.controller.setNotice(model.reason ?? 'This voice model is unavailable. Check /login.');
    }
    if (!model || !selected || this.closed) return false;
    const voice = await dialogs.select('Voice', [{ value: '', label: 'Provider default' }, ...model.voices.map(value => ({ value, label: value }))],
      { initialValue: selected === current.model ? current.voice ?? '' : '' });
    if (voice === undefined) return false;
    const initialKey = this.key;
    const keyChoices = process.platform === 'darwin' ? ['right-option', ...functionKeys] : functionKeys;
    let key = await dialogs.select('Voice key', [...keyChoices.map(value => ({ value, label: value === 'right-option' ? 'Right Option (⌥)'
      : `${voiceKeyLabel(value)}${value === defaultVoiceKey() ? ' (default)' : ''}` })),
      { value: 'custom', label: 'Custom…' }], { initialValue: keyChoices.includes(initialKey) ? initialKey : 'custom' });
    if (key === 'custom') {
      let value = keyChoices.includes(initialKey) ? '' : initialKey;
      let title = 'Voice shortcut';
      for (;;) {
        const input = await dialogs.input(title, value, { placeholder: 'Example: ctrl+f8' });
        if (input === undefined) return false;
        key = parseVoiceKey(input);
        if (key) break;
        value = input; title = 'Choose a valid shortcut that is not a typing key, Enter, or Esc.';
      }
    }
    if (!key || this.closed) return false;
    const modelChanged = current.model !== selected || current.voice !== (voice || undefined);
    const engine = modelChanged ? await this.connectExisting() : undefined;
    const nextCall = engine?.status().mode === 'call';
    if (nextCall && !await dialogs.confirm('Save voice settings?', 'Changes apply to the next call.')) return false;
    if (this.closed) return false;
    const config = { model: selected, ...(voice ? { voice } : {}), key };
    if ((await this.controller.perform('config.set', { scope: 'global', values: { voice: config } })).outcome !== 'accepted') return false;
    this.config = config;
    this.controller.setNotice(nextCall ? 'Voice settings saved for the next call.' : 'Voice settings saved.');
    this.keepNativeKey();
    return true;
  }

  /** A saved model, or else any model the daemon can use; otherwise says why voice can't start. */
  private async usable(config: VoiceConfig): Promise<boolean> {
    if (voiceSettingsFromConfig(config)) return true;
    const response = await this.controller.perform('host.voice.models', {});
    if (response.outcome !== 'accepted' || this.closed) return false;
    try { resolveVoiceSettings(config, response.result.models); }
    catch (error) { this.controller.setNotice(error instanceof Error ? error.message : String(error)); return false; }
    return true;
  }

  private readConfig(): Promise<VoiceConfig | undefined> {
    return this.readingConfig ??= this.controller.perform('config.get', { scope: 'global' }).then(response => {
      if (response.outcome !== 'accepted') return undefined;
      return this.config = response.result.values.voice ?? {};
    }).finally(() => { this.readingConfig = undefined; });
  }

  private async sendPress(key: KeyId, action: 'down' | 'tap'): Promise<VoiceEngineHandle | undefined> {
    if (!this.supported) { this.controller.setNotice(unsupported); return; }
    const config = this.config ?? await this.readConfig();
    if (this.closed || !config || key !== this.key) return;
    if (!this.engine && !await this.usable(config)) return;
    const engine = this.engine ?? await this.ensure();
    if (!engine || this.closed) return;
    this.focusSession();
    engine.dispatch({ type: 'key', action });
    return engine;
  }

  /**
   * The engine's native listener hears right Option, so the TUI keeps an engine running once the user has saved that key.
   * The default key alone doesn't start one: that would run a voice process and ask for Accessibility for users who never use voice.
   */
  private keepNativeKey(): void {
    if (this.closed || this.engine || this.ensuring || !this.supported || process.platform !== 'darwin' || this.config?.key !== 'right-option') return;
    const now = performance.now();
    if (now - this.nativeStartedAt < NATIVE_RESTART_MS) return;
    this.nativeStartedAt = now;
    void this.ensure().catch(error => this.reportError(error));
  }

  private queueKeyEvent(action: () => void | Promise<void>): void {
    this.keyEvents = this.keyEvents.then(() => { if (!this.closed) return action(); }).catch(error => this.reportError(error));
  }

  private connectExisting(): Promise<RemoteVoiceEngine | undefined> {
    if (this.closed || this.engine) return Promise.resolve(this.engine);
    return this.ensuring ?? (this.connecting ??= this.connectControl({ agentDir: this.agentDir, timeoutMs: 200 })
      .then(engine => this.adopt(engine)).finally(() => { this.connecting = undefined; }));
  }

  private ensure(): Promise<RemoteVoiceEngine | undefined> {
    if (this.closed || this.engine) return Promise.resolve(this.engine);
    return this.ensuring ??= (async () => {
      const existing = await this.connecting?.catch(() => undefined);
      if (this.closed || existing) return existing;
      return this.adopt(await this.ensureEngine({ agentDir: this.agentDir, ...this.engineArgs.length ? { args: this.engineArgs } : {} }));
    })().finally(() => { this.ensuring = undefined; });
  }

  private async adopt(engine: RemoteVoiceEngine | undefined): Promise<RemoteVoiceEngine | undefined> {
    if (!engine) return;
    if (this.closed) { await engine.close(); return; }
    this.engine = engine;
    this.handleFocus(true);
    this.writeTerminal(ENABLE_FOCUS_REPORTING);
    const unsubscribe = this.unsubscribeStatus = engine.onStatus(status => this.updateStatus(status));
    this.updateStatus(engine.status());
    void engine.lost.then(() => {
      if (this.engine !== engine) return;
      unsubscribe();
      this.engine = undefined;
      this.writeTerminal(DISABLE_FOCUS_REPORTING);
      this.focusedSession = undefined;
      if (this.held?.engine === engine) this.held = undefined;
      if (this.segment) { this.segment = ''; this.requestRender(); }
      this.keepNativeKey();
    });
    return engine;
  }

  private updateStatus(status: VoiceStatus): void {
    const segment = statusSegment(status);
    if (this.segment !== segment) { this.segment = segment; this.requestRender(); }
    const previousError = this.statusError;
    this.statusError = status.error;
    if (status.error && status.error !== previousError) this.controller.setNotice(status.error);
  }

  private focusSession(force = false): void {
    const session = this.controller.sessionId;
    if (!this.engine || this.focusedSession === session && !force) return;
    this.focusedSession = session;
    if (session) this.engine.dispatch({ type: 'focus', session });
  }

  private reportError(error: unknown): void {
    if (!this.closed) this.controller.setNotice(error instanceof Error ? error.message : String(error));
  }
}
