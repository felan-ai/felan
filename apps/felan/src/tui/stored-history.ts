import { CLIENT_ROW_LIMITS, type Message, type OperationParams, type ResponseFor, type SessionSnapshot } from '@felan-ai/session-protocol';

type HistoryPage = SessionSnapshot['history'];

export class StoredHistory {
  private head: HistoryPage | undefined;
  private retained: Message[] = [];
  private oldest: string | undefined;
  private generation = 0;

  get entries(): readonly Message[] { return this.retained; }
  get cursor(): string | undefined { return this.oldest; }

  merge(head: HistoryPage): void {
    const previous = this.head;
    this.head = head;
    const tail = this.retained.at(-1);
    // A reopen can skip more rows than fit in the head. Do not join across an unproven gap.
    if (!previous || previous.branch !== head.branch ||
      (previous.cursor !== head.cursor && !head.entries.some(message => message.entryId === tail?.entryId))) {
      this.generation++;
      this.oldest = head.cursor;
      this.retained = [...indexEntries(head.entries).values()];
    } else if (head.entries !== previous.entries) {
      const merged = indexEntries(this.retained);
      for (const message of head.entries) merged.set(message.entryId, message);
      this.retained = [...merged.values()];
    }
  }

  async loadOlder(read: (params: OperationParams<'session.history'>) => Promise<ResponseFor<'session.history'>>): Promise<boolean> {
    const head = this.head;
    const cursor = this.oldest;
    if (!head || cursor === undefined) return false;
    const generation = this.generation;
    const response = await read({ cursor, limit: CLIENT_ROW_LIMITS.before, branch: head.branch, revision: head.revision });
    if (generation !== this.generation || cursor !== this.oldest || response.outcome !== 'accepted') return false;
    const page = response.result;
    if (page.branch !== head.branch) return false;
    if (page.cursor === cursor) throw new Error('Session history cursor repeated.');

    // The cursor marks the join even if the bounded snapshot has since dropped the messages near it.
    const older = indexEntries(page.entries);
    for (const message of this.retained) older.delete(message.entryId);
    if (older.size) this.retained = [...older.values(), ...this.retained];
    this.oldest = page.cursor;
    return true;
  }
}

function indexEntries(entries: readonly Message[]): Map<string, Message> {
  return new Map(entries.map(message => [message.entryId, message]));
}
