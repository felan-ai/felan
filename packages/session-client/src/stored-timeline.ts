import { readStoredRow, type ClientStoredRow, type PublishedEvent } from '@felan-ai/session-protocol';

export interface StoredTimelineView {
  readonly rows: readonly PublishedEvent[];
  readonly earlier: boolean;
  readonly from: number;
}

export interface OlderPosition { before: number; archived: boolean }
export interface OlderPage {
  rows: readonly ClientStoredRow[];
  position: OlderPosition;
  more: boolean;
}

type TimelineRow = ReturnType<typeof readStoredRow>;
const sequence = (row: TimelineRow) => row.kind === 'event' ? row.event.seq : row.seq;

export class StoredTimeline {
  private readonly loaded = new Map<number, TimelineRow>();
  private readonly offered = new Map<number, ClientStoredRow>();
  private readonly fromCache = new Set<number>();
  private snapshot = new Map<number, TimelineRow>();
  private before: number | undefined;
  private archived = false;
  private more = false;
  generation = 0;

  get position(): OlderPosition | undefined {
    if (this.more && this.before !== undefined && this.before > 1) return { before: this.before, archived: this.archived };
  }

  view() {
    const readable: PublishedEvent[] = [];
    const unreadable = { newer: false, invalid: false };
    const rows = new Map(this.loaded);
    for (const [seq, row] of this.snapshot) {
      if (!rows.has(seq) || this.fromCache.has(seq)) rows.set(seq, row);
    }
    for (const row of [...rows.values()].sort((a, b) => sequence(a) - sequence(b))) {
      if (row.kind === 'event') readable.push(row.event);
      else unreadable[row.kind] = true;
    }
    const timeline: StoredTimelineView = Object.freeze({ rows: Object.freeze(readable), earlier: !!this.position, from: this.before! });
    return { timeline, unreadable };
  }

  open(snapshot: readonly ClientStoredRow[], page: readonly ClientStoredRow[], before: number, previousCursor: number): void {
    if (before - 1 > previousCursor) {
      this.loaded.clear();
      this.fromCache.clear();
      this.before = undefined;
    }
    if (this.before === undefined || before < this.before) {
      this.before = before;
      this.more = before > 1;
      this.archived = false;
      this.generation++;
    }
    this.snapshot = new Map(snapshot.map(row => [row.seq, readStoredRow(row)]));
    this.advance(page);
    for (const seq of this.offered.keys()) if (seq >= this.before) this.offered.delete(seq);
    this.useOffered();
  }

  advance(rows: readonly ClientStoredRow[]): void {
    for (const row of rows) {
      this.loaded.set(row.seq, readStoredRow(row));
      this.fromCache.delete(row.seq);
    }
  }

  prepend({ rows, position, more }: OlderPage): void {
    this.advance(rows);
    this.before = Math.min(this.before ?? position.before, position.before);
    this.archived = position.archived;
    this.more = more;
    for (const row of rows) this.offered.delete(row.seq);
    this.useOffered();
  }

  offer(rows: readonly ClientStoredRow[], session: string): boolean {
    const expected = session.toLowerCase();
    for (const row of rows) {
      if (row.session.toLowerCase() === expected && Number.isSafeInteger(row.seq) && row.seq > 0 &&
        (this.before === undefined || row.seq < this.before)) this.offered.set(row.seq, row);
    }
    return this.useOffered();
  }

  private useOffered(): boolean {
    if (this.before === undefined) return false;
    const initial = this.before;
    for (let seq = this.before - 1; this.offered.has(seq); seq--) {
      this.loaded.set(seq, readStoredRow(this.offered.get(seq)!));
      this.fromCache.add(seq);
      this.offered.delete(seq);
      this.before = seq;
    }
    return this.before !== initial;
  }
}
