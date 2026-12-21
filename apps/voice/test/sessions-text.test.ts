import { describe, expect, it } from 'vitest';
import { excerpt, stripControls } from '../src/sessions/text.js';

describe('portable session text', () => {
  it('strips CSI, OSC, escape sequences and C0/C1 controls but preserves line structure', () => {
    expect(stripControls('\u001b[31mred\u001b[0m\n\tline\u0000\u0007\u0085\u009b2K')).toBe('red\n\tline');
    expect(stripControls('\u001b]8;;https://example.com\u0007link\u001b]8;;\u001b\\')).toBe('link');
    expect(stripControls('\u009dtitle\u009ctext\u001bM')).toBe('text');
    expect(stripControls('keep\u001b]unfinished title')).toBe('keep');
    expect(stripControls('\u001bPprivate\npayload\u001b\\visible\u0090hidden\u009c')).toBe('visible');
  });

  it('does not expose terminal payloads or fenced code in spoken excerpts', () => {
    expect(excerpt('\u001b[32mPassed\u001b[0m\n```ts\nsecret();\n```\n\u001b]0;title\u0007Done.', 80)).toBe('Passed Done.');
    expect(excerpt('Hello\n\tindented code\nworld', 80)).toBe('Hello world');
  });
});
