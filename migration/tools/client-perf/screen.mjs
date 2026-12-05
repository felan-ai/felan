const sequence = /^(?:\x1b\[([\x30-\x3f]*)([\x20-\x2f]*)([\x40-\x7e])|\x1b\]([^\x07\x1b]*)(?:\x07|\x1b\\)|\x1b(?:P|_|\^)[^\x1b]*\x1b\\|\x1b([78DEM=>c]))/u;
const controls = /[\x00-\x1f\x7f]/u;
const wide = /[\u1100-\u115f\u2329\u232a\u2e80-\ua4cf\uac00-\ud7a3\uf900-\ufaff\ufe10-\ufe19\ufe30-\ufe6f\uff01-\uff60\uffe0-\uffe6\u{20000}-\u{3fffd}]/u;
const combining = /^[\p{Mark}\u200d\ufe0f]+$/u;
const emoji = /\p{Emoji_Presentation}|\uFE0F|\u20e3/u;
const nonAscii = /[^\x20-\x7e]/u;
const graphemes = new Intl.Segmenter();
const clamp = (n, limit) => Math.min(Math.max(0, n), limit - 1);

export class Screen {
  constructor(width, height, reply) {
    Object.assign(this, { width, height, reply, decoder: new TextDecoder(), pending: '', unknown: new Set(), alternate: false,
      synced: false, wrap: true, x: 0, y: 0, saved: [0, 0], main: null });
    this.lines = this.blank();
  }
  blank() { return Array.from({ length: this.height }, () => this.row()); }
  row() { return Array(this.width).fill(' '); }
  text() { return this.lines.map(row => row.join('').trimEnd()).join('\n'); }
  linefeed() {
    if (this.y === this.height - 1) { this.lines.shift(); this.lines.push(this.row()); }
    else this.y++;
  }
  print(text) {
    const put = (cluster, width) => {
      if (width === 0) {
        let col = this.x - 1;
        if (this.lines[this.y][col] === '') col--;
        if (col >= 0) this.lines[this.y][col] += cluster;
        return;
      }
      if (this.x + width > this.width) {
        if (this.wrap) { this.x = 0; this.linefeed(); }
        else this.x = this.width - width;
      }
      const row = this.lines[this.y];
      if (row[this.x] === '') row[this.x - 1] = ' ';
      if (row[this.x + width] === '') row[this.x + width] = ' ';
      row[this.x++] = cluster;
      if (width === 2) row[this.x++] = '';
    };
    if (nonAscii.test(text)) {
      for (const { segment } of graphemes.segment(text)) put(segment, combining.test(segment) ? 0 : wide.test(segment) || emoji.test(segment) ? 2 : 1);
    } else for (const char of text) put(char, 1);
  }
  csi(params, intermediate, command) {
    const args = params.split(';').map(Number), [a, b] = args, n = a || 1;
    const erase = (start, end) => this.lines[this.y].fill(' ', start, end);
    switch (command) {
      case 'H': case 'f': this.x = clamp((b || 1) - 1, this.width); this.y = clamp(n - 1, this.height); return;
      case 'G': case '`': this.x = clamp(n - 1, this.width); return;
      case 'd': this.y = clamp(n - 1, this.height); return;
      case 'A': case 'B': case 'E': case 'F':
        this.y = clamp(this.y + (command === 'A' || command === 'F' ? -n : n), this.height);
        this.x = command === 'E' || command === 'F' ? 0 : clamp(this.x, this.width); return;
      case 'C': case 'D': this.x = clamp(this.x + (command === 'D' ? -n : n), this.width); return;
      case 'J':
        if (a === 2) this.lines = this.blank();
        else if (a === 0 || a === 1) {
          erase(a === 0 ? this.x : 0, a === 0 ? this.width : this.x + 1);
          for (let i = a === 0 ? this.y + 1 : 0; i < (a === 0 ? this.height : this.y); i++) this.lines[i] = this.row();
        } else if (a !== 3) break;
        return;
      case 'K':
        if (a > 2) break;
        erase(a === 0 ? this.x : 0, a === 1 ? this.x + 1 : this.width); return;
      case 'X': erase(this.x, this.x + n); return;
      case 's': this.saved = [this.x, this.y]; return;
      case 'u':
        if (params === '?') this.reply('\x1b[?0u');
        else if (params === '') [this.x, this.y] = this.saved;
        else if (!/^[><=]/.test(params)) break;
        return;
      case 'c': this.reply(params.startsWith('>') ? '\x1b[>0;0;0c' : '\x1b[?1;2c'); return;
      case 'n': if (a === 6) this.reply(`\x1b[${this.y + 1};${clamp(this.x, this.width) + 1}R`); else if (a === 5) this.reply('\x1b[0n'); else break; return;
      case 't': if (a === 16) this.reply('\x1b[6;16;8t'); else if (a === 18) this.reply(`\x1b[8;${this.height};${this.width}t`); else break; return;
      case 'm': return;
      case 'q': if (intermediate === ' ') return; break;
      case 'h': case 'l': {
        const on = command === 'h';
        if (!params.startsWith('?')) break;
        for (const mode of params.slice(1).split(';')) {
          if (mode === '2026') this.synced = on;
          else if (mode === '7') this.wrap = on;
          else if (['47', '1047', '1049'].includes(mode) && this.alternate !== on) {
            this.alternate = on;
            if (on) { this.main = [this.lines, this.x, this.y]; this.lines = this.blank(); this.x = this.y = 0; }
            else [this.lines, this.x, this.y] = this.main;
          } else if (!['1', '12', '25', '47', '1000', '1002', '1003', '1004', '1005', '1006', '1015', '1047', '1049', '2004', '2031'].includes(mode)) {
            this.unknown.add(`CSI ?${mode}${command}`);
          }
        }
        return;
      }
    }
    this.unknown.add(`CSI ${params}${intermediate}${command}`);
  }
  feed(bytes) {
    let input = this.pending + this.decoder.decode(bytes, { stream: true });
    this.pending = '';
    while (input.length) {
      const pos = input.search(controls);
      if (pos === -1) { this.print(input); return; }
      if (pos) { this.print(input.slice(0, pos)); input = input.slice(pos); }
      const char = input[0];
      if (char === '\x1b') {
        const match = input.match(sequence);
        if (!match) {
          if (input.length < 4096 && (input.length === 1 || /^[\x1b][\[\]P_^]/.test(input))) {
            this.pending = input; return;
          }
          this.unknown.add(`ESC ${JSON.stringify(input[1])}`);
          input = input.slice(2); continue;
        }
        const [, params, space, command, osc, escape] = match;
        if (command) this.csi(params, space, command);
        else if (osc === '10;?' || osc === '11;?') this.reply(`\x1b]${osc.slice(0, 2)};rgb:${osc[1] === '0' ? 'cccc/cccc/cccc' : '0000/0000/0000'}\x07`);
        else if (escape === '7') this.saved = [this.x, this.y];
        else if (escape === '8') [this.x, this.y] = this.saved;
        else if (escape === 'D' || escape === 'E') { if (escape === 'E') this.x = 0; this.linefeed(); }
        else if (escape === 'M') { if (this.y === 0) { this.lines.pop(); this.lines.unshift(this.row()); } else this.y--; }
        else if (escape && escape !== '=' && escape !== '>') this.unknown.add(`ESC ${escape}`);
        input = input.slice(match[0].length);
        continue;
      }
      if (char === '\r') this.x = 0;
      else if (char === '\n' || char === '\x0b' || char === '\x0c') this.linefeed();
      else if (char === '\b') this.x = Math.max(0, this.x - 1);
      else if (char === '\t') this.x = clamp((this.x + 8) & ~7, this.width);
      else if (!['\x07', '\x00', '\x7f'].includes(char)) this.unknown.add(`C0 ${char.charCodeAt(0)}`);
      input = input.slice(1);
    }
  }
}

export function difference(left, right) {
  const a = left.split('\n'), b = right.split('\n');
  for (let i = 0; i < Math.max(a.length, b.length); i++) {
    if (a[i] === b[i]) continue;
    const x = [...(a[i] ?? '')], y = [...(b[i] ?? '')];
    let column = 0;
    while (column < x.length && x[column] === y[column]) column++;
    return { line: i + 1, column: column + 1, expected: a[i] ?? null, actual: b[i] ?? null };
  }
}
