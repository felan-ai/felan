export const reachableProviderStatusRule = 'memory-reachable-processing-repeat: accept one or two consecutive root Memory: processing · 5 pending notifications followed by status removal.';

export function reachableProviderStatus(notifications) {
  const processing = { session: '$root', change: 'presentation.updated', presentation: 'memory', text: 'Memory: processing · 5 pending' };
  const removed = { session: '$root', change: 'presentation.removed' };
  const same = (left, right) => JSON.stringify(left) === JSON.stringify(right);
  return notifications.length === 3 && same(notifications[0], processing) && same(notifications[1], processing) && same(notifications[2], removed)
    ? notifications.slice(1) : notifications;
}
