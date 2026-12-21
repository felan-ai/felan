import { type AutocompleteItem, type KeyId } from '@earendil-works/pi-tui';
import { VOICE_LANGUAGES } from '@felan-ai/voice-protocol';
import { connectVoiceApp, defaultVoiceKey, ensureVoiceApp, PENDING_UPDATES_NOTICE,
  voiceKeyLabel, type RemoteVoiceEngine, type VoiceChoices, type VoiceSettingsUpdate, type VoiceStatus } from '@felan-ai/voice-app/client';
import { resolveInstalledVoiceHostEntrypoint } from '../voice-entrypoint.js';
import type { TuiSessionController } from './controller.js';
import type { TuiDialogHost } from './dialogs.js';
import { isClientKey } from './keybindings.js';

const unsupported = 'This Felan daemon has no voice support. Update Felan.';
const functionKeys = ['f8', 'f9', 'f10', 'f12'];
const STATUS_TIMEOUT_MS = 10_000;

export function voiceCompletions(prefix: string): AutocompleteItem[] {
  return ['setup', 'stop'].filter(value => value.startsWith(prefix)).map(value => ({ value, label: value }));
}

function parseVoiceKey(value: string): KeyId | 'right-option' | undefined {
  const key = value.trim().toLowerCase();
  if (key === 'right-option') return process.platform === 'darwin' ? key : undefined;
  // The standalone client needs Enter and Esc for its own controls.
  if (/^(?:shift\+)?(?:.|space)$/u.test(key) || ['enter', 'return', 'escape', 'esc', 'ctrl+m', 'ctrl+['].includes(key)) return;
  return isClientKey(key) ? key : undefined;
}

function statusSegment(status: VoiceStatus): string {
  // The TUI already shows its sessions, so only notices such as a missing permission belong in its footer.
  if (status.notice && status.notice !== PENDING_UPDATES_NOTICE) return status.notice;
  if (status.phase === 'off') return '';
  return `voice · ${status.phase === 'listening' && status.mode === 'push-to-talk' ? 'push to talk' : status.phase}`;
}

export interface TerminalVoiceControl {
  connect?: typeof connectVoiceApp;
  ensure?: typeof ensureVoiceApp;
  /** Voice host arguments that select this client's daemon. */
  args?: readonly string[];
}

export class TerminalVoice {
  private readonly connectControl;
  private readonly ensureEngine;
  private readonly engineArgs;
  private engine: RemoteVoiceEngine | undefined;
  private connecting: Promise<RemoteVoiceEngine | undefined> | undefined;
  private ensuring: Promise<RemoteVoiceEngine | undefined> | undefined;
  private readonly statusWaiters = new Set<() => void>();
  private readonly unsubscribeController;
  private unsubscribeStatus: (() => void) | undefined;
  private focusedSession: string | undefined;
  private closed = false;
  private statusError: string | undefined;
  private segment = '';

  constructor(private readonly controller: TuiSessionController, private readonly agentDir: string,
    private readonly requestRender: () => void, control: TerminalVoiceControl = {}) {
    this.connectControl = control.connect ?? connectVoiceApp;
    this.ensureEngine = control.ensure ?? ensureVoiceApp;
    this.engineArgs = control.args ?? [];
    this.unsubscribeController = controller.subscribe(() => this.focusSession());
  }

  get statusText(): string { return this.segment; }
  private get supported(): boolean { return this.controller.client.capabilities?.operations.includes('host.voice.models') === true; }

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
    if (!this.controller.sessionId) { this.controller.setNotice('No session is attached. Use /new or /sessions.'); return false; }
    const engine = await this.ensure();
    if (!engine || this.closed) return false;
    const status = await this.waitForChoices(engine);
    if (!status || this.closed) return false;
    if (!status.settings && !status.choices?.models.some(model => model.available)) {
      this.controller.setNotice(status.error ?? status.notice ?? status.choices?.models.find(model => model.reason)?.reason ?? 'No voice models are available.');
      return false;
    }
    this.focusSession(true);
    engine.dispatch({ type: 'call.start' });
    return true;
  }

  async close(): Promise<void> {
    this.closed = true;
    for (const cancel of this.statusWaiters) cancel();
    this.unsubscribeController(); this.unsubscribeStatus?.();
    const engine = this.engine; this.engine = undefined; this.segment = '';
    await engine?.close();
  }

  private async setup(dialogs: TuiDialogHost): Promise<boolean> {
    const engine = await this.ensure();
    if (!engine || this.closed) return false;
    if (!engine.features.includes('settings')) { this.controller.setNotice('This voice app cannot change settings. Update Felan.'); return false; }
    const status = await this.waitForChoices(engine);
    if (!status || this.closed) return false;
    let { models } = status.choices!;
    if (!models.length) { this.controller.setNotice('No voice models are available.'); return false; }
    const current = { ...status.settings, model: status.settings ? `${status.settings.provider}/${status.settings.model}` : undefined };
    let selected = current.model;
    let model: VoiceChoices['models'][number] | undefined;
    while (!this.closed) {
      models = engine.status().choices?.models ?? models;
      const choices = models.map(candidate => ({ value: candidate.model, label: candidate.label,
        ...(candidate.reason ? { description: candidate.reason } : {}) }));
      selected = await dialogs.select('Voice setup', choices, selected ? { initialValue: selected } : {});
      models = engine.status().choices?.models ?? models;
      model = models.find(candidate => candidate.model === selected);
      if (!model) return false;
      if (model.available) break;
      this.controller.setNotice(model.reason ?? 'This voice model is unavailable. Check /login.');
    }
    if (!model || !selected || this.closed) return false;
    const voice = await dialogs.select('Voice', [{ value: '', label: 'Provider default' }, ...model.voices.map(value => ({ value, label: value }))],
      { initialValue: selected === current.model ? current.voice ?? '' : '' });
    if (voice === undefined) return false;
    const language = await dialogs.select('Language', [{ value: '', label: 'Auto (match the language I speak)' },
      ...status.choices!.languages.map(({ id, label }) => ({ value: id, label }))], { initialValue: current.language ?? '' });
    if (language === undefined) return false;
    const initialKey = parseVoiceKey(current.key ?? '') ?? defaultVoiceKey();
    const keyChoices = process.platform === 'darwin' ? ['right-option', ...functionKeys] : functionKeys;
    let key = await dialogs.select('Voice key (felan voice)', [...keyChoices.map(value => ({ value, label: value === 'right-option' ? 'Right Option (⌥)'
      : `${voiceKeyLabel(value)}${value === defaultVoiceKey() ? ' (default)' : ''}` })),
      { value: 'custom', label: 'Custom…' }], { initialValue: keyChoices.includes(initialKey) ? initialKey : 'custom' });
    if (key === 'custom') {
      let value = keyChoices.includes(initialKey) ? '' : initialKey;
      let title = 'Voice shortcut (felan voice)';
      for (;;) {
        const input = await dialogs.input(title, value, { placeholder: 'Example: ctrl+f8' });
        if (input === undefined) return false;
        key = parseVoiceKey(input);
        if (key) break;
        value = input; title = 'Choose a valid shortcut that is not a typing key, Enter, or Esc.';
      }
    }
    if (!key || this.closed) return false;
    const updates = await dialogs.select('Session updates', [
      { value: 'immediate', label: 'Speak right away (default)' },
      { value: 'after-you-speak', label: 'Wait until I next speak' },
    ], { initialValue: current.updates ?? 'immediate' });
    if ((updates !== 'immediate' && updates !== 'after-you-speak') || this.closed) return false;
    const languageId = VOICE_LANGUAGES.find(candidate => candidate.id === language)?.id;
    const modelChanged = current.model !== selected || current.voice !== (voice || undefined) || current.language !== languageId;
    const nextCall = modelChanged && engine.status().mode === 'call';
    if (nextCall && !await dialogs.confirm('Save voice settings?', 'Changes apply to the next call.')) return false;
    if (this.closed) return false;
    const settings: VoiceSettingsUpdate = { model: selected, voice: voice || null, language: languageId ?? null, key, updates };
    const confirmation = this.waitForStatus(engine, next => next.notice === 'Could not save voice settings.' || !!next.notice?.startsWith('Voice settings saved')
      && next.settings?.provider + '/' + next.settings?.model === selected && next.settings?.voice === (voice || undefined)
      && next.settings?.language === languageId && next.settings?.key === key && next.settings?.updates === updates, false);
    engine.dispatch({ type: 'settings', settings });
    const saved = await confirmation;
    if (this.closed) return false;
    if (!saved) { this.controller.setNotice('Timed out waiting for the voice app to save settings.'); return false; }
    if (saved.notice === 'Could not save voice settings.') { this.controller.setNotice(saved.error ?? saved.notice); return false; }
    this.controller.setNotice(saved.notice ?? (nextCall ? 'Voice settings saved for the next call.' : 'Voice settings saved.'));
    return true;
  }

  private async waitForChoices(engine: RemoteVoiceEngine): Promise<VoiceStatus | undefined> {
    const status = await this.waitForStatus(engine, status => status.choices !== undefined);
    if (!status && !this.closed) this.controller.setNotice(engine.status().error ?? engine.status().notice ?? 'Timed out waiting for voice setup choices.');
    return status;
  }

  private waitForStatus(engine: RemoteVoiceEngine, accepts: (status: VoiceStatus) => boolean, current = true): Promise<VoiceStatus | undefined> {
    if (this.closed) return Promise.resolve(undefined);
    if (current && accepts(engine.status())) return Promise.resolve(engine.status());
    return new Promise(resolve => {
      const finish = (status?: VoiceStatus) => {
        clearTimeout(timer); unsubscribe(); this.statusWaiters.delete(cancel); resolve(status);
      };
      const cancel = () => finish();
      const timer = setTimeout(cancel, STATUS_TIMEOUT_MS);
      const unsubscribe = engine.onStatus(status => { if (accepts(status)) finish(status); });
      this.statusWaiters.add(cancel);
      if (current && accepts(engine.status())) finish(engine.status());
    });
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
      return this.adopt(await this.ensureEngine({ agentDir: this.agentDir, entrypoint: resolveInstalledVoiceHostEntrypoint(),
        ...this.engineArgs.length ? { args: this.engineArgs } : {} }));
    })().finally(() => { this.ensuring = undefined; });
  }

  private async adopt(engine: RemoteVoiceEngine | undefined): Promise<RemoteVoiceEngine | undefined> {
    if (!engine) return;
    if (this.closed) { await engine.close(); return; }
    this.focusedSession = this.controller.sessionId;
    this.engine = engine;
    const unsubscribe = this.unsubscribeStatus = engine.onStatus(status => this.updateStatus(status));
    this.updateStatus(engine.status());
    void engine.lost.then(() => {
      if (this.engine !== engine) return;
      for (const cancel of this.statusWaiters) cancel();
      unsubscribe();
      this.engine = undefined;
      this.focusedSession = undefined;
      if (this.segment) { this.segment = ''; this.requestRender(); }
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
}
