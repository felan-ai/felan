import type { KeybindingsManager, Theme } from '@earendil-works/pi-coding-agent';
import { Container, Loader, getKeybindings, isKeyRelease, Text, TruncatedText, VStack, type Component, type TUI } from '@earendil-works/pi-tui';
import type { AgentViewTranscript } from '../subagents/types.js';
import { AgentTranscript, type AgentToolPresentation } from '../subagents/agent-transcript.js';
import { TuiSessionController, connectionText } from './controller.js';
import { projectTuiTranscript, transcriptNoteText } from './transcript.js';
import { TranscriptScrollView } from './transcript-scroll.js';
import { TuiDialogs } from './dialogs.js';
import { createCommandAutocomplete, submitTuiInput, tuiCommands, type DaemonAction } from './commands.js';
import { statusText, uiText } from '../client/ui.js';
import type { Execution, Presentation, Prompt } from '@felan-ai/session-protocol';
import { AgentRailEditor } from '../subagents/agent-navigator.js';
import { clientSelectListTheme, defaultClientTheme } from './theme.js';
import { isPowerlinePresentation, processStatus } from '../client/powerline-presenter.js';
import { startupHeader, startupPrompts } from './startup-header.js';
import { ToolInspector, inspectTools } from './tool-inspector.js';
import { CommandHelp, commandHelp } from './command-help.js';
import { remoteHistoryInput } from './remote.js';
import type { OpenBrowser } from './browser.js';
import type { TerminalVoice } from './voice.js';
import type { FelanAccount } from '../client/account/index.js';
import { OWN_DEVICE, type AttachmentState } from '../client/sessions.js';

const WORKING_FRAMES = ['⠐◉ ', '⠈◉ ', ' ◉⠁', ' ◉⠂', ' ◉⠄', '⠠◉ '];

export class DaemonTuiScreen {
  readonly editor: AgentRailEditor;
  readonly transcript: AgentTranscript;
  readonly scroll: TranscriptScrollView;
  readonly component: Component;
  readonly dialogs: TuiDialogs;
  private readonly queuedMessages = new Container();
  private readonly activity = new Container();
  private readonly notices = new Container();
  private readonly header = new Text('', 1, 1);
  private readonly historyHint = new Text('', 1, 0);
  private readonly storedStatus = new Text('', 1, 0);
  private readonly footer = new Container();
  private readonly inline = new Container();
  private executions: readonly Execution[] = [];
  private inlineActive = false;
  private readonly theme: () => Theme;
  private working: Loader | undefined;
  private workingMessage: string | undefined;
  private stale = false;
  private lastClear = 0;
  private readonly unsubscribe: () => void;
  private readonly removeInput: () => void;
  private readonly keys = getKeybindings();
  private disposed = false;
  private submitting: Promise<void> | undefined;
  private restoring: Promise<void> | undefined;
  private queuedSubmit: string | undefined;
  private historyStart: { session: string; first: string | undefined; older: boolean } | undefined;

  constructor(private readonly controller: TuiSessionController, private readonly tui: TUI, private readonly options: {
    cwd: string;
    exit(): void;
    openBrowser: OpenBrowser;
    daemon?(action: DaemonAction, force: boolean): Promise<void>;
    preferences?(): Promise<boolean>;
    login?(provider?: string): Promise<boolean>;
    logout?(): Promise<boolean>;
    dependencies?(): Promise<boolean>;
    ui?(): Promise<boolean>;
    voice?: TerminalVoice;
    account: FelanAccount;
    hasRenderer?(element: Presentation): boolean;
    agents?(id?: string): Promise<void>;
    settings?: () => AgentViewTranscript['settings'];
    toolPresentation?: (name: string) => AgentToolPresentation | undefined;
    theme?: () => Theme;
    quietStartup?: () => boolean | 'header';
  }) {
    const initialTheme = options.theme ? undefined : defaultClientTheme();
    const theme = options.theme ?? (() => initialTheme!);
    this.theme = theme;
    const selectList = clientSelectListTheme(theme);
    const voiceFooter: Component = { render: width => {
      const status = options.voice?.statusText;
      return status ? new TruncatedText(theme().fg('dim', status), 1, 0).render(width) : [];
    }, invalidate() {} };
    this.dialogs = new TuiDialogs(tui, theme, component => this.showInline(component), () => {
      const width = tui.terminal.columns;
      return Math.max(1, tui.terminal.rows - this.editor.renderRail(width).length - this.storedStatus.render(width).length - this.footer.render(width).length - voiceFooter.render(width).length);
    });
    this.editor = new AgentRailEditor(tui, { borderColor: text => {
      if (controller.openingStored !== undefined || controller.stored?.unavailable.includes('model')) return theme().fg('dim', text);
      if (!controller.stored && this.editor?.getText().trimStart().startsWith('!')) return theme().getBashModeBorderColor()(text);
      return theme().getThinkingBorderColor(controller.snapshot?.thinking ?? 'off')(text);
    }, selectList },
    this.keys as unknown as KeybindingsManager, { listLocalSubagents: () => this.executions }, theme,
    id => { void options.agents?.(id).catch(error => controller.setNotice(errorText(error))); }, () => false);
    this.editor.setPaddingX(1);
    const autocomplete = createCommandAutocomplete(controller, options.cwd);
    let completionCwd = controller.localCwd;
    let storedCompletion = !!controller.stored;
    this.editor.setAutocompleteProvider(autocomplete);
    this.transcript = new AgentTranscript(tui, this.keys, name => controller.stored ? undefined : options.toolPresentation?.(name), theme);
    const intro = new Container();
    intro.addChild(this.header);
    intro.addChild({ render: width => this.controller.stored || this.controller.openingStored !== undefined || this.controller.history.length || this.controller.snapshot?.history.entries.length || this.controller.promptEchoes.length
      ? [] : startupPrompts(this.theme(), width, options.quietStartup?.()), invalidate() {} });
    intro.addChild(this.historyHint);
    this.scroll = new TranscriptScrollView(intro, this.transcript, this.notices);
    // Session updates can arrive faster than frames; the first entry applies them once per frame, before the rest render.
    const stack = new VStack([{ component: { render: () => { if (this.stale) this.applyUpdates(); return []; }, invalidate() {} } },
      { component: this.scroll, basis: 0, grow: 1, minSize: 0 },
      { component: this.queuedMessages, shrink: 0, visible: () => !this.inlineActive },
      { component: this.activity, shrink: 0, visible: () => !this.inlineActive },
      { component: this.editor, shrink: 0, visible: () => !this.inlineActive },
      { component: this.inline, visible: () => this.inlineActive, shrink: 1, minSize: 1 },
      { component: voiceFooter, shrink: 0 },
      { component: this.storedStatus, shrink: 0 },
      { component: this.footer, shrink: 0 },
      { component: { render: width => this.editor.renderRail(width), invalidate() {} }, shrink: 0 }]);
    this.component = stack;
    this.editor.onSubmit = text => {
      this.editor.setText(text);
      if (this.restoring) return;
      if (this.submitting) { this.queuedSubmit = text; this.editor.addToHistory(remoteHistoryInput(text)); this.editor.setText(''); }
      else this.trackSubmission(this.submit(text));
    };
    this.removeInput = tui.addInputListener(data => {
      // A terminal can deliver a release long after its press, such as when a multiplexer releases held keys on focus loss.
      if (tui.hasOverlay() || this.inlineActive || isKeyRelease(data)) return undefined;
      for (const [key, command] of [['app.agents.open', '/agents'], ['app.history.search', '/prompt-history'], ['app.tools.inspect', '/tools']] as const) {
        if (this.keys.matches(data, key)) { this.action(command); return { consume: true }; }
      }
      if (this.keys.matches(data, 'app.exit') && !this.editor.getText()) { options.exit(); return { consume: true }; }
      if (this.keys.matches(data, 'app.message.dequeue') && !this.editor.isRailFocused() && !this.editor.isShowingAutocomplete()) {
        if (controller.supports('queue.clear')) { void this.restoreQueuedMessages(); return { consume: true }; }
        if (controller.stored) { controller.setNotice(OWN_DEVICE); return { consume: true }; }
      }
      if (this.keys.matches(data, 'app.interrupt') && !this.editor.isRailFocused() && !this.editor.isShowingAutocomplete() && controller.snapshot && !['idle', 'interrupted'].includes(controller.snapshot.run.state)) {
        void this.interrupt().catch(error => controller.setNotice(errorText(error))); return { consume: true };
      }
      if (this.keys.matches(data, 'app.clear')) {
        this.queuedSubmit = undefined;
        const now = Date.now();
        if (now - this.lastClear < 500) options.exit();
        else { this.editor.setText(''); this.lastClear = now; tui.requestRender(); }
        return { consume: true };
      }
      if (this.keys.matches(data, 'app.model.select')) { this.action('/model'); return { consume: true }; }
      for (const [key, command] of [['app.session.new', '/new'], ['app.session.tree', '/tree'], ['app.session.fork', '/fork'], ['app.session.resume', '/sessions']] as const) {
        if (this.keys.matches(data, key)) { this.action(command); return { consume: true }; }
      }
      if (this.keys.matches(data, 'app.model.cycleForward') || this.keys.matches(data, 'app.model.cycleBackward')) {
        if (controller.stored?.unavailable.includes('catalog')) {
          controller.setNotice(controller.stored.readOnly ? 'This session is read-only.' : controller.supports('set_model')
            ? 'The model list is unavailable. Use /model provider/model-id.' : 'The session host does not support changing models.');
          return { consume: true };
        }
        const models = controller.snapshot?.catalog.models ?? []; const current = controller.snapshot?.model;
        const at = models.findIndex(model => model.provider === current?.provider && model.id === current?.id);
        const step = this.keys.matches(data, 'app.model.cycleBackward') ? -1 : 1;
        if (models.length) { const model = models[(at + step + models.length) % models.length]!; this.action(`/model ${model.provider}/${model.id}`); }
        return { consume: true };
      }
      if (this.keys.matches(data, 'app.thinking.cycle')) {
        if (controller.stored?.unavailable.includes('catalog')) {
          controller.setNotice(controller.stored.readOnly ? 'This session is read-only.' : controller.supports('set_thinking')
            ? 'The thinking level list is unavailable. Use /thinking to set a level.' : 'The session host does not support changing thinking levels.');
          return { consume: true };
        }
        const snapshot = controller.snapshot;
        if (snapshot) {
          const model = snapshot.catalog.models.find(model => model.provider === snapshot.model.provider && model.id === snapshot.model.id);
          if (model?.thinking.length) this.action(`/thinking ${model.thinking[(model.thinking.indexOf(snapshot.thinking) + 1) % model.thinking.length]}`);
        }
        return { consume: true };
      }
      if (this.keys.matches(data, 'app.message.followUp')) {
        const text = this.editor.getExpandedText();
        if (text && !this.submitting && !this.restoring) {
          this.editor.addToHistory(remoteHistoryInput(text)); this.editor.setText('');
          this.trackSubmission(controller.submit(text, 'follow_up').then(accepted => {
            if (!accepted && !this.editor.getText()) this.editor.setText(text);
          }).catch(error => {
            if (!this.editor.getText()) this.editor.setText(text);
            controller.setNotice(errorText(error));
          }).finally(() => { tui.requestRender(); }));
        }
        return { consume: true };
      }
      if (this.transcript.handleInput(data)) {
        if (this.keys.matches(data, 'app.tools.expand')) {
          const inspect = this.keys.getKeys('app.tools.inspect').map(key => key.replace(/\b[a-z]/gu, letter => letter.toUpperCase())).join('/');
          this.controller.setNotice(`Tool output: ${this.transcript.toolsExpanded ? 'expanded' : 'collapsed'}${inspect ? ` · ${inspect} full details` : ''}`);
        }
        return { consume: true };
      }
      return undefined;
    });
    this.unsubscribe = controller.subscribe(() => {
      const cwd = controller.localCwd;
      const stored = !!controller.stored;
      if (completionCwd !== cwd || storedCompletion !== stored) {
        completionCwd = cwd; storedCompletion = stored;
        this.editor.setAutocompleteProvider(autocomplete);
      }
      this.editor.disableSubmit = controller.busy || !!this.restoring; this.stale = true; tui.requestRender();
    });
    this.refresh();
  }

  focus(): void { this.tui.setFocus(this.editor); }
  refreshPresentation(): void {
    this.working?.setIndicator(this.workingIndicator());
    this.component.invalidate(); this.refresh(); this.tui.requestRender(true);
  }
  setFooter(component?: Component): void {
    this.footer.clear(); if (component) this.footer.addChild(component); this.tui.requestRender();
  }
  setExecutions(executions: readonly Execution[]): void {
    this.executions = executions; this.tui.requestRender();
  }

  private showInline(component: Component): () => void {
    this.inlineActive = true; this.inline.addChild(component); this.tui.setFocus(component); this.tui.requestRender();
    return () => {
      this.inline.removeChild(component); this.inlineActive = false;
      this.focus(); this.tui.requestRender();
    };
  }

  private action(command: string): void {
    if (!this.submitting && !this.restoring) this.trackSubmission(this.submit(command, true));
  }

  private trackSubmission(pending: Promise<void>): void {
    this.submitting = pending.finally(() => {
      this.submitting = undefined;
      const text = this.queuedSubmit; this.queuedSubmit = undefined;
      if (!this.disposed && text !== undefined) {
        if (this.restoring) this.editor.setText([text, this.editor.getText()].filter(text => text.trim()).join('\n\n'));
        else if (!this.editor.getExpandedText()) this.trackSubmission(this.submit(text));
      }
    });
  }

  private restoreQueuedMessages(): Promise<void> {
    this.restoring ??= this.restoreQueue().finally(() => {
      this.restoring = undefined; this.editor.disableSubmit = this.controller.busy; this.tui.requestRender();
    });
    this.editor.disableSubmit = true;
    return this.restoring;
  }

  private async restoreQueue(): Promise<void> {
    try {
      while (this.submitting) await this.submitting;
      if (!this.controller.snapshot?.queue.length) { this.controller.setNotice('No queued messages to restore'); return; }
      const session = this.controller.sessionId;
      if (!session) throw new Error('No session is attached.');
      const response = await this.controller.perform('queue.clear', {}, session);
      if (response.outcome !== 'accepted') return;
      const { steering, followUp } = response.result;
      const count = steering.length + followUp.length;
      if (count) this.editor.setText([...steering, ...followUp, this.editor.getText()].filter(text => text.trim()).join('\n\n'));
      this.controller.setNotice(count ? `Restored ${count} queued message${count === 1 ? '' : 's'} to editor` : 'No queued messages to restore');
    } catch (error) { this.controller.setNotice(errorText(error)); }
  }

  private async interrupt(): Promise<void> {
    try {
      if (this.restoring) await this.restoring;
      else if ((this.controller.snapshot?.queue.length || this.submitting) && this.controller.supports('queue.clear')) await this.restoreQueuedMessages();
    } finally { await this.controller.cancel(); }
  }

  async submit(text: string, preserveDraft = false): Promise<void> {
    const storedHistory = !!this.controller.stored && text.trim() === '/history';
    if (!preserveDraft) { this.editor.addToHistory(remoteHistoryInput(text)); this.editor.setText(''); this.tui.requestRender(); }
    try {
      if (text.trim() === '/tools') {
        await this.dialogs.custom<void>(done => new ToolInspector(() => inspectTools(this.controller.history, this.controller.snapshot),
          this.theme, () => this.tui.requestRender(), () => done()));
        return;
      }
      if (text.trim() === '/help' || text.trim() === '/hotkeys') {
        await this.dialogs.custom<void>(done => new CommandHelp(commandHelp(this.keys, tuiCommands(this.controller)), () => this.tui.requestRender(), () => done()), { overlay: true, overlayOptions: { width: '90%', maxHeight: '90%' } });
        return;
      }
      if (/^\/agents(?:\s|$)/u.test(text.trim())) {
        if (this.controller.stored) this.controller.refuseOwnDevice();
        await this.options.agents?.(text.trim().slice(7).trim() || undefined);
        return;
      }
      if (this.controller.stored && /^\/prompt-history(?:\s|$)/u.test(text.trim())) this.controller.refuseOwnDevice();
      if (await submitTuiInput(this.controller, this.dialogs, text, { ...this.options, theme: this.theme,
        requestRender: () => this.tui.requestRender(), setDraft: value => this.editor.setText(value) })) {
        if (!preserveDraft && !storedHistory) {
          this.scroll.scrollToEnd();
        }
      } else if (!preserveDraft && !text.trimStart().startsWith('/') && !this.editor.getText()) this.editor.setText(text);
    } catch (error) {
      const message = errorText(error);
      if (!preserveDraft && (!text.trimStart().startsWith('/') || message === OWN_DEVICE) && !this.editor.getText()) this.editor.setText(text);
      this.controller.setNotice(message);
    }
    finally { if (!this.disposed) this.tui.requestRender(); }
  }

  private refresh(): void {
    this.update(); this.tui.requestRender();
  }

  /**
   * An exception inside a frame would stop the terminal, so a failed update is shown instead. It is not reported through the
   * controller, whose notes would schedule another update.
   */
  private applyUpdates(): void {
    try { this.update(); }
    catch (error) { this.notices.addChild(new Text(this.theme().fg('error', uiText(`Cannot update the screen: ${errorText(error)}`)), 1, 1)); }
  }

  /** Rebuilds the screen from the controller. It also runs inside a frame, so it requests another frame only for real changes. */
  private update(): void {
    this.stale = false;
    if (this.disposed) return;
    const snapshot = this.controller.snapshot; const state = this.controller.state;
    const { stored, openingStored, history, hasOlderHistory } = this.controller;
    const previous = this.historyStart;
    const first = history[0]?.id;
    if (stored && previous && previous.session === snapshot?.session && (previous.older && !hasOlderHistory
      || previous.first && previous.first !== first && history.some(message => message.id === previous.first))) this.scroll.keepPositionOnPrepend();
    this.historyStart = snapshot ? { session: snapshot.session, first, older: hasOlderHistory } : undefined;
    const connection = this.controller.client.status;
    const remote = !!stored || openingStored !== undefined;
    this.header.setText(startupHeader(this.theme(), this.keys, this.transcript.toolsExpanded, this.options.quietStartup?.(),
      remote ? { shell: false, interrupt: !!stored && this.controller.supports('cancel') } : undefined));
    this.historyHint.setText(hasOlderHistory ? this.theme().fg('dim', 'Older messages are available. Use /history to load them.') : '');
    const hostStatus = openingStored !== undefined ? `Connecting to ${hostLabel(openingStored)}…` : stored && storedStatusText(stored);
    this.storedStatus.setText(hostStatus ? this.theme().fg('dim', hostStatus) : '');
    this.notices.clear(); this.activity.clear(); this.queuedMessages.clear();
    const notice = (text: string, color: 'warning' | 'error' | 'muted' = 'muted') => {
      const component = new Text(this.theme().fg(color, uiText(text)), 1, 1);
      this.notices.addChild(component); return component;
    };
    const connectionError = this.controller.client.connectionError;
    const reconnecting = remote ? !!stored && !stored.readOnly && state?.status === 'recovering'
      : !connectionError && (connection === 'connecting' || (connection === 'disconnected' && !!this.controller.client.reconnection)
      || (connection === 'ready' && (state?.status === 'disconnected' || state?.status === 'recovering')));
    if (remote) {
      if (openingStored === undefined && state?.status === 'blocked' && !stored?.readOnly) notice(this.controller.blockedText, 'warning');
    } else if (connectionError) notice(connectionError.message, 'warning');
    else if (state?.status === 'blocked') notice(`${this.controller.blockedText} Use /reconnect to retry.`, 'warning');
    else if (!reconnecting && connection !== 'ready') notice(connectionText(this.controller.client) ?? 'Daemon connection is unavailable.', 'warning');
    else if (!snapshot && !reconnecting && !this.controller.starting) notice('No session attached. Use /new or /sessions.', 'warning');
    if (!stored?.unavailable.includes('policy') && snapshot?.policy.effective === 'acp-strict') notice('Approvals required.');
    if (snapshot?.queue.length) {
      for (const item of snapshot.queue) this.queuedMessages.addChild(new TruncatedText(this.theme().fg('dim',
        uiText(`${item.kind === 'steer' ? 'Steering' : 'Follow-up'}: ${queueLabel(item.prompt)}`)), 1, 0));
      const dequeue = this.keys.getKeys('app.message.dequeue').map(key => key.replace(/\b[a-z]/gu, letter => letter.toUpperCase())).join('/');
      if (dequeue && this.controller.supports('queue.clear')) {
        this.queuedMessages.addChild(new TruncatedText(this.theme().fg('dim', `↳ ${dequeue} to edit all queued messages`), 1, 0));
      }
    }
    try {
      const presentation = fallbackPresentations(snapshot?.presentation ?? [], this.options.hasRenderer);
      const hasPowerline = snapshot?.presentation.some(item => item.kind === 'view' && isPowerlinePresentation(item));
      const processes = processStatus(snapshot?.processes ?? []);
      if (!hasPowerline && processes) notice(processes);
      for (const item of presentation) {
        if (item.kind === 'status' && item.id !== 'working' && !hasPowerline) notice(statusText(item));
        else if (item.kind === 'progress') notice(`${item.label}: ${item.state}${item.fraction === undefined ? '' : ` (${Math.round(item.fraction * 100)}%)`}`);
      }
    } catch { notice('Extension status is unavailable.', 'warning'); }
    // Without a session there is no transcript to scroll with, so pending notes stay visible here.
    if (!snapshot) for (const note of this.controller.notes) {
      notice(transcriptNoteText(note), note.level === 'info' ? 'muted' : note.level);
    }
    const running = !stored?.readOnly && state?.status === 'live' && snapshot && ['running', 'cancelling'].includes(snapshot.run.state);
    if (!stored?.readOnly && state?.status === 'live' && snapshot?.run.state === 'waiting') notice('Waiting for UI');
    if (reconnecting || running) {
      const status = snapshot?.presentation.find(item => item.kind === 'status' && item.id === 'working');
      const message = reconnecting ? stored ? 'Reconnecting to session…' : 'Reconnecting…' : status?.kind === 'status' ? statusText(status) : 'Working';
      if (!this.working) this.working = new Loader(this.tui, text => this.editor.borderColor(text), text => this.editor.borderColor(text), message, this.workingIndicator());
      else if (this.workingMessage !== message) this.working.setMessage(message);
      this.workingMessage = message;
      this.activity.addChild(this.working);
    } else { this.working?.stop(); this.working = undefined; this.workingMessage = undefined; }
    this.editor.disableSubmit = this.controller.busy || !!this.restoring;
    if (snapshot) {
      try {
        this.transcript.showProjection(projectTuiTranscript(snapshot, this.controller.history, this.options.settings?.() ?? {
          hideThinking: false, showImages: true, imageWidthCells: 60, outputPad: 1, toolMode: 'grouped',
        }, this.controller.notes, this.controller.promptEchoes, stored));
      } catch (error) { notice(`Cannot render transcript: ${errorText(error)}`, 'error'); }
    } else if (previous) this.transcript.detach();
  }

  private workingIndicator() {
    return { frames: WORKING_FRAMES.map(frame => this.theme().fg('accent', frame)), intervalMs: 120 };
  }

  async dispose(): Promise<void> {
    if (this.disposed) return;
    this.disposed = true; this.working?.stop(); this.unsubscribe(); this.removeInput(); this.dialogs.dispose(); this.transcript.dispose();
    if (this.submitting) await this.submitting;
    if (this.restoring) await this.restoring;
  }
}

function errorText(error: unknown): string { return error instanceof Error ? error.message : String(error); }

const readOnlyStatus: Record<NonNullable<NonNullable<AttachmentState['stored']>['readOnly']>, string> = {
  offline: 'the host is offline.', revoked: 'the device was removed.', needs_update: 'Felan on the host needs an update.',
  not_shared: 'the session is no longer shared.', closed: 'the session is closed.',
};

function hostLabel(name: string | undefined): string { return uiText(name ?? '').replace(/\s+/gu, ' ').trim() || 'Felan'; }

function storedStatusText(stored: NonNullable<AttachmentState['stored']>): string {
  return [`Host: ${hostLabel(stored.host?.name)}`, stored.readOnly && `Read-only: ${readOnlyStatus[stored.readOnly]}`,
    stored.partial && 'Some session data is missing.', stored.unreadable.newer && 'Some content needs a newer Felan.',
    stored.unreadable.invalid && 'Some content could not be read.'].filter(Boolean).join(' · ');
}

function queueLabel(prompt: Prompt): string {
  const parts = [prompt.text, ...(prompt.attachments ?? []).map(part => part.type === 'text' ? part.text : part.type === 'image' ? '[image]' : part.name ?? part.uri)];
  return parts.filter(Boolean).join(' ').replace(/\s+/gu, ' ').trim();
}

/** @internal */
export function fallbackPresentations(presentation: readonly Presentation[], hasRenderer?: (element: Presentation) => boolean): readonly Presentation[] {
  return presentation.filter(element => !hasRenderer?.(element));
}
