export type FelanAccountErrorKind = 'unsupported' | 'signed_out' | 'denied' | 'expired' | 'update_required' | 'rate_limited' | 'unavailable' | 'cancelled';

const messages: Record<FelanAccountErrorKind, string> = {
  unsupported: 'This Felan server does not support client sign-in yet.',
  signed_out: 'You are signed out of Felan. Run /remote login to sign in.',
  denied: 'Felan did not approve this request.',
  expired: 'Felan sign-in or pairing approval expired. Start again.',
  update_required: 'Update Felan to sign in to this server.',
  rate_limited: 'Felan received too many requests. Try again later.',
  unavailable: 'Felan is unavailable. Try again later.',
  cancelled: 'Felan sign-in was cancelled.',
};

export class FelanAccountError extends Error {
  constructor(readonly kind: FelanAccountErrorKind) {
    super(messages[kind]);
    this.name = 'FelanAccountError';
  }
}
