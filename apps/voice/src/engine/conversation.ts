import type { VoiceAnnouncement } from '../contracts.js';

export type ConversationEntry =
  | { readonly kind: 'user' | 'felan' | 'action'; readonly text: string }
  | { readonly kind: 'update'; readonly update: VoiceAnnouncement['kind']; readonly origin: 'voice' | 'ambient'; readonly title: string; readonly text: string };

const MAX_ENTRIES = 80;
const MAX_TEXT = 1_000;

export class Conversation {
  private readonly items = new Map<string | symbol, ConversationEntry>();

  add(entry: ConversationEntry, key?: string): void {
    const text = entry.text.trim().slice(0, MAX_TEXT);
    if (!text) return;
    this.items.set(key ?? Symbol(), { ...entry, text });
    const oldest = this.items.keys().next().value;
    if (this.items.size > MAX_ENTRIES && oldest !== undefined) this.items.delete(oldest);
  }

  remove(key: string): void { this.items.delete(key); }

  get entries(): readonly ConversationEntry[] { return [...this.items.values()]; }
}
