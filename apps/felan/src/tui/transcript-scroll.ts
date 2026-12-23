import { Container, ScrollView, type Component } from '@earendil-works/pi-tui';

class TranscriptContent extends Container {
  width = 0;
  rows: readonly string[] = [];

  override render(width: number): readonly string[] {
    this.width = width;
    return this.rows = super.render(width);
  }
}

export class TranscriptScrollView extends ScrollView {
  private readonly content: TranscriptContent;
  private anchor: { width: number; top: number; rows: readonly string[]; start: number; height: number } | undefined;

  constructor(private readonly intro: Component, ...children: Component[]) {
    const content = new TranscriptContent();
    for (const child of [intro, ...children]) content.addChild(child);
    super(content, { follow: 'end', primary: true, scrollbar: 'auto' });
    this.content = content;
  }

  keepPositionOnPrepend(): void {
    if (this.isFollowingEnd || !this.viewportHeight) return;
    const { width, rows } = this.content;
    const top = this.scrollTop;
    const start = Math.max(top, this.intro.render(width).length);
    this.anchor = { width, top, start, rows: rows.slice(start, top + this.viewportHeight), height: rows.length };
  }

  override updateLayout(contentHeight: number, viewportHeight: number, requestRender: () => void): void {
    super.updateLayout(contentHeight, viewportHeight, requestRender);
    const anchor = this.anchor;
    this.anchor = undefined;
    const { width, rows } = this.content;
    if (!anchor || anchor.width !== width) return;
    // Measure against text already on screen so a reply appended during the fetch does not count as prepended history.
    const heightDelta = contentHeight - anchor.height;
    const introHeight = this.intro.render(width).length;
    for (let i = 0; i < anchor.rows.length; i++) {
      if (!anchor.rows[i]?.trim()) continue;
      const sample = anchor.rows.slice(i, i + 3);
      const matches = (_row: string, index: number) => index >= introHeight && sample.every((row, offset) => row === rows[index + offset]);
      const first = rows.findIndex(matches);
      if (first < 0 || rows.some((row, index) => index > first && matches(row, index))) continue;
      this.scrollTo(anchor.top + first - anchor.start - i, { disableFollow: true });
      return;
    }
    this.scrollTo(anchor.top + heightDelta, { disableFollow: true });
  }
}
