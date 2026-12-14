import type { Terminal } from '@earendil-works/pi-tui';

export const ENABLE_FOCUS_REPORTING = '\x1b[?1004h';
export const DISABLE_FOCUS_REPORTING = '\x1b[?1004l';

export function terminalFocus(data: string): boolean | undefined {
  if (data === '\x1b[I') return true;
  if (data === '\x1b[O') return false;
}

export function observeTerminalFocus(terminal: Terminal, onFocus: (focused: boolean) => void): Terminal {
  return new Proxy(terminal, { get(target, property) {
    if (property === 'start') {
      const start: Terminal['start'] = (onInput, onResize) => target.start(data => {
        // Pi's viewport can consume focus reports before application input listeners see them.
        const focused = terminalFocus(data);
        if (focused !== undefined) onFocus(focused);
        onInput(data);
      }, onResize);
      return start;
    }
    const value: unknown = Reflect.get(target, property, target);
    return typeof value === 'function' ? value.bind(target) : value;
  } });
}
