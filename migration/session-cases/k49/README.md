# Powerline subscription timing on a stored root

Run from the worktree root on macOS with Node 22.23.4, the existing TypeScript build and a release build of `felan-daemon`. Run one comparison at a time.

```sh
node migration/session-cases/k49/record.mjs record ts
node migration/session-cases/k49/record.mjs compare ts
node migration/session-cases/k49/record.mjs compare /path/to/release/felan-daemon
```

Pass `during-publication` or `after-publication` to check just one case. `record ts` captures each case twice and requires the captures to agree. It does not replace existing references. `capture` prints a capture without reading or writing a reference.

The recorder creates a fresh isolated runtime with a generated Codex transcript and synthetic credentials. Only Powerline is enabled. Both daemons run under a macOS sandbox that permits loopback connections but denies other outbound network connections. The fixture forbids add-on installation and puts stubs for `claude` and `agy` first on `PATH`.

In `during-publication`, an invalid fixture token makes the HTTP request fail before any connection. The TypeScript preload holds the first publication open until the subscription refresh settles. It does not change the result, the notification handlers or the publisher's queue. In `after-publication`, a local proxy accepts the usage connection and closes it without an answer only after the client receives the last status of the first publication. No sleep decides either order.

Each reference keeps the snapshot presentation and every notification until 500 ms of quiet after the final subscription view. Only fixture paths and opaque UI identifiers are substituted. The during case has 16 notifications. The after case has 25.

To regenerate the Rust test's expected subscription states from the original's captures, run:

```sh
jq -n --slurpfile during migration/session-cases/k49/during-publication.json \
  --slurpfile after migration/session-cases/k49/after-publication.json '
  def states: [.presentation[], .notifications[].change.presentation
    | .items[]? | select(.id == "subscription") | .values.data | fromjson];
  {"during-publication": ($during[0] | states), "after-publication": ($after[0] | states)}
' > crates/felan-ext-powerline/tests/publication.json
```
