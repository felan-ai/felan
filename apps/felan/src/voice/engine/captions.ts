import type { VoiceCaption } from '../contracts.js';

type Speaker = 'user' | 'felan';
const LIMIT = 40;
const MAX_TEXT = 2_000;
const MERGE_WINDOW_MS = 1_500;
const ID_PREFIX = 'caption-';
const normalize = (text: string) => text.trim().replace(/\s+/g, ' ');

export class Captions {
  entries: readonly VoiceCaption[] = [];
  private readonly open = new Map<Speaker, { captionId: string; turnId: string | undefined; updatedAt: number }>();
  private readonly lastDone = new Map<Speaker, number>();
  private sequence = 0;

  get cursor(): number { return this.sequence; }

  after(cursor: number): readonly VoiceCaption[] {
    return this.entries.filter(caption => Number(caption.id.slice(ID_PREFIX.length)) > cursor);
  }

  delta(speaker: Speaker, text: string, turnId: string | undefined, now: number): boolean {
    const previous = this.open.get(speaker);
    // Delta-only streams don't identify turn boundaries; a pause starts a new caption.
    const newTurn = this.turnChanged(speaker, turnId) || Boolean(previous && !previous.turnId && !turnId && now - previous.updatedAt >= MERGE_WINDOW_MS);
    if (newTurn) this.finish(speaker);
    const current = this.find(speaker);
    if (current) {
      this.replace({ ...current, text: (current.text + text).slice(0, MAX_TEXT) });
      this.open.set(speaker, { captionId: current.id, turnId: turnId ?? previous?.turnId, updatedAt: now });
    } else {
      this.open.set(speaker, { captionId: this.add(speaker, text, false), turnId, updatedAt: now });
    }
    return newTurn;
  }

  finish(speaker: Speaker): void {
    const current = this.find(speaker);
    this.open.delete(speaker);
    if (current) this.replace({ ...current, final: true });
  }

  turnDone(speaker: Speaker, text: string | undefined): void {
    if (text) {
      this.finish(speaker);
      const transcript = normalize(text);
      const [first, ...duplicates] = this.after(this.lastDone.get(speaker) ?? 0).filter(caption =>
        caption.speaker === speaker && transcript.includes(normalize(caption.text)),
      );
      if (first) {
        this.entries = this.entries.flatMap(caption => {
          if (caption === first) return [{ ...caption, text, final: true }];
          return duplicates.includes(caption) ? [] : [caption];
        });
      } else this.add(speaker, text, true);
    } else this.finish(speaker);
    this.lastDone.set(speaker, this.sequence);
  }

  action(text: string): void {
    this.add('action', text, true);
  }

  private turnChanged(speaker: Speaker, turnId: string | undefined): boolean {
    const previousId = this.open.get(speaker)?.turnId;
    return previousId !== undefined && turnId !== undefined && turnId !== previousId;
  }

  private find(speaker: Speaker): VoiceCaption | undefined {
    const id = this.open.get(speaker)?.captionId;
    return this.entries.find(caption => caption.id === id);
  }

  private add(speaker: VoiceCaption['speaker'], text: string, final: boolean): string {
    const id = `${ID_PREFIX}${++this.sequence}`;
    this.entries = [...this.entries.slice(-(LIMIT - 1)), { id, speaker, text, final }];
    return id;
  }

  private replace(updated: VoiceCaption): void {
    this.entries = this.entries.map(caption => caption.id === updated.id ? updated : caption);
  }
}
