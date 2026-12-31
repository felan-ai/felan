import { Type, type Static } from 'typebox';
import { validateBase64 } from './data.js';
import { ProtocolValidationError, utf8Bytes } from './limits.js';
import { parseSchema, text } from './schema.js';
import { WORKSPACE_LIMITS, WorkspaceFrameSchema, parseWorkspaceFrame, type WorkspaceFrame } from './workspace.js';

// Leave room for part metadata and keep full parts on a base64 quantum boundary.
const partBytes = Math.floor((WORKSPACE_LIMITS.messageBytes - 256) / 4) * 3;
const sequence = Type.Integer({ minimum: 1, maximum: Number.MAX_SAFE_INTEGER });
const whole = Type.Object({ type: Type.Literal('frame'), sequence, frame: WorkspaceFrameSchema }, { additionalProperties: false });
const part = Type.Object({
  type: Type.Literal('part'), sequence, first: sequence,
  size: Type.Integer({ minimum: partBytes + 1, maximum: WORKSPACE_LIMITS.frameBytes }),
  data: text(partBytes / 3 * 4, 1),
}, { additionalProperties: false });
const ack = Type.Object({ type: Type.Literal('ack'), sequence }, { additionalProperties: false });
export const WorkspaceMessageSchema = Type.Union([whole, part, ack], { 'x-maxEncodedBytes': WORKSPACE_LIMITS.messageBytes });
export type WorkspaceMessage = Static<typeof WorkspaceMessageSchema>;
export type WorkspaceAck = Static<typeof ack>;
export type WorkspaceDataMessage = Exclude<WorkspaceMessage, WorkspaceAck>;

function invalid(message: string): never {
  throw new ProtocolValidationError('invalid_request', message);
}

function partCount(size: number): number {
  return Math.ceil(size / partBytes);
}

export function parseWorkspaceMessage(value: unknown): WorkspaceMessage {
  const message = parseSchema(WorkspaceMessageSchema, value);
  if (message.type === 'part') {
    const offset = (message.sequence - message.first) * partBytes;
    if (!Number.isSafeInteger(message.first + (partCount(message.size) - 1)) || offset < 0 || offset >= message.size ||
      validateBase64(message.data, partBytes) !== Math.min(partBytes, message.size - offset)) {
      invalid('Invalid workspace part range or size');
    }
  }
  return message;
}

const encoder = new TextEncoder();
const decoder = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true });

function encodedBytes(value: WorkspaceMessage): number {
  return utf8Bytes(JSON.stringify(value));
}

/** Each direction numbers data messages consecutively starting at 1. Acknowledgements echo those numbers. */
export function encodeWorkspaceFrame(value: WorkspaceFrame, firstSequence: number): WorkspaceDataMessage[] {
  const frame = parseWorkspaceFrame(value);
  const whole: WorkspaceDataMessage = { type: 'frame', sequence: parseSchema(sequence, firstSequence), frame };
  if (encodedBytes(whole) <= WORKSPACE_LIMITS.messageBytes) return [whole];
  const bytes = encoder.encode(JSON.stringify(frame));
  const count = partCount(bytes.length);
  parseSchema(sequence, firstSequence + (count - 1));
  return Array.from({ length: count }, (_, index) => {
    const chunk = bytes.subarray(index * partBytes, (index + 1) * partBytes);
    let binary = '';
    for (let offset = 0; offset < chunk.length; offset += 8192) binary += String.fromCharCode(...chunk.subarray(offset, offset + 8192));
    return { type: 'part', sequence: firstSequence + index, first: firstSequence, size: bytes.length, data: btoa(binary) };
  });
}

export type WorkspaceDecodeResult = WorkspaceAck | { type: 'data'; acknowledgementDue: boolean; frame?: WorkspaceFrame };
interface Assembly { chunks: Map<number, string>; size: number; last: number }

/** Use one decoder per direction and discard it when the channel closes or a message fails validation. */
export class WorkspaceFrameDecoder {
  #floor = 0;
  #highest = 0;
  #received = new Set<number>();
  #assemblies = new Map<number, Assembly>();
  #lostMessages = 0;
  #unacknowledgedBytes = 0;
  #firstUnacknowledgedAt = 0;

  get lostMessages(): number { return this.#lostMessages; }

  push(value: unknown, now = Date.now()): WorkspaceDecodeResult {
    const message = parseWorkspaceMessage(value);
    if (message.type === 'ack') return message;
    const sequence = message.sequence;
    if (sequence <= this.#floor || this.#received.has(sequence)) {
      return { type: 'data', acknowledgementDue: this.#acknowledgementDue(now) };
    }
    this.#highest = Math.max(this.#highest, sequence);
    this.#expireGaps(this.#highest - WORKSPACE_LIMITS.reorderMessages);
    const frame = message.type === 'part' ? this.#addPart(message) : this.#wholeFrame(message);
    this.#received.add(sequence);
    while (this.#received.delete(this.#floor + 1)) this.#floor++;
    if (this.#unacknowledgedBytes === 0) this.#firstUnacknowledgedAt = now;
    this.#unacknowledgedBytes += utf8Bytes(JSON.stringify(value));
    const result = { type: 'data', acknowledgementDue: this.#acknowledgementDue(now) } as const;
    return frame ? { ...result, frame } : result;
  }

  /** Call after a due push or from a transport timer. Both calls must use the same clock. */
  takeAcknowledgement(now = Date.now()): WorkspaceAck | undefined {
    if (!this.#acknowledgementDue(now)) return;
    this.#unacknowledgedBytes = 0;
    return { type: 'ack', sequence: this.#highest };
  }

  #acknowledgementDue(now: number): boolean {
    return this.#unacknowledgedBytes >= WORKSPACE_LIMITS.acknowledgementBytes ||
      (this.#unacknowledgedBytes > 0 && now - this.#firstUnacknowledgedAt >= WORKSPACE_LIMITS.acknowledgementIdleMs);
  }

  #expireGaps(through: number): void {
    if (through <= this.#floor) return;
    for (const [first, { last, chunks }] of this.#assemblies) {
      for (let seq = Math.max(first, this.#floor + 1); seq <= Math.min(last, through); seq++) {
        if (!chunks.has(seq)) {
          this.#assemblies.delete(first);
          break;
        }
      }
    }
    let lost = through - this.#floor;
    for (const seq of this.#received) {
      if (seq <= through) {
        this.#received.delete(seq);
        lost--;
      }
    }
    this.#lostMessages += lost;
    this.#floor = through;
  }

  #wholeFrame(message: Static<typeof whole>): WorkspaceFrame {
    for (const [first, { last }] of this.#assemblies) {
      if (message.sequence >= first && message.sequence <= last) invalid('Workspace message overlaps a multipart frame');
    }
    return message.frame;
  }

  #addPart(message: Static<typeof part>): WorkspaceFrame | undefined {
    const { first, size, sequence, data } = message;
    const count = partCount(size);
    let assembly = this.#assemblies.get(first);
    if (assembly) {
      if (assembly.size !== size) invalid('Workspace part changed the frame size');
    } else {
      if (first <= this.#floor) return;
      const last = first + (count - 1);
      for (let seq = first; seq <= last; seq++) {
        if (this.#received.has(seq)) invalid('Workspace part overlaps a received message');
      }
      for (const [start, other] of this.#assemblies) {
        if (first <= other.last && last >= start) invalid('Workspace multipart frames overlap');
      }
      assembly = { chunks: new Map(), size, last };
      this.#assemblies.set(first, assembly);
    }
    // Only one assembly can span the floor. All other buffered chunks are inside the reorder allowance.
    assembly.chunks.set(sequence, data);
    if (assembly.chunks.size !== count) return;
    this.#assemblies.delete(first);
    const bytes = new Uint8Array(size);
    for (const [seq, chunk] of assembly.chunks) {
      const binary = atob(chunk);
      const offset = (seq - first) * partBytes;
      for (let index = 0; index < binary.length; index++) bytes[offset + index] = binary.charCodeAt(index);
    }
    let frame: unknown;
    try { frame = JSON.parse(decoder.decode(bytes)); }
    catch { return invalid('Invalid UTF-8 or JSON workspace frame'); }
    return parseWorkspaceFrame(frame);
  }
}

/** Reserve before sending each data message. If the window is full, wait for an acknowledgement and try the same message. */
export class WorkspaceSendWindow {
  #nextSequence = 1;
  #pending = new Map<number, number>();
  #unacknowledgedBytes = 0;

  get nextSequence(): number { return this.#nextSequence; }
  get unacknowledgedBytes(): number { return this.#unacknowledgedBytes; }

  trySend(message: WorkspaceDataMessage): boolean {
    if (message.sequence !== this.#nextSequence) invalid('Workspace sends require consecutive sequence numbers');
    const bytes = encodedBytes(message);
    if (bytes > WORKSPACE_LIMITS.messageBytes) invalid('Workspace message limit exceeded');
    if (this.#unacknowledgedBytes + bytes > WORKSPACE_LIMITS.unacknowledgedBytes) return false;
    this.#unacknowledgedBytes += bytes;
    this.#pending.set(message.sequence, bytes);
    this.#nextSequence++;
    return true;
  }

  acknowledge(ack: WorkspaceAck): boolean {
    if (!this.#pending.has(ack.sequence)) return false;
    for (const [sequence, bytes] of this.#pending) {
      if (sequence > ack.sequence) break;
      this.#pending.delete(sequence);
      this.#unacknowledgedBytes -= bytes;
    }
    return true;
  }
}
