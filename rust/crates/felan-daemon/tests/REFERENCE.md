# TypeScript test map

The source links point to the checkout used for this port. Parameterized rows cover each Unix variant unless noted. `typescript_client` also checks the built TypeScript client against the Rust listener.

The missing-JavaScript-descriptor case cannot occur for `UnixStream`. Its test counterpart injects a credential lookup failure. The Rust ownership subscription cannot throw. The interrupted-setup test replaces the endpoint between bind and registration instead. Rust rejects a dispatch permit that outlives preparation at compile time. The runtime test checks double dispatch. The readiness test covers the receipt, probe, invalid acknowledgement and EOF. Detached launch, child exit, signals and log rotation belong to the supervisor.

## daemon-ownership.test.ts

| TypeScript case | Rust test or exclusion |
| --- | --- |
| [resolves the real account independently of HOME and refuses production paths in isolated targets](../../../../apps/daemon/test/daemon-ownership.test.ts#L78) | `rejects_production_and_account_coordinator` |
| [admits exactly one owner under simultaneous launches](../../../../apps/daemon/test/daemon-ownership.test.ts#L91) | `contenders_ledger_and_dynamic_roots` |
| [does not recreate a vanished advisory claim lock](../../../../apps/daemon/test/daemon-ownership.test.ts#L99) | `paused_owner_and_abrupt_death` |
| [does not apply runtime privacy policy to advisory POSIX claim probes](../../../../apps/daemon/test/daemon-ownership.test.ts#L109) | `contenders_ledger_and_dynamic_roots` |
| [propagates an unexpected kernel error from an advisory POSIX claim probe](../../../../apps/daemon/test/daemon-ownership.test.ts#L118) | `advisory_probe_and_hourly_refresh` |
| [removes a private stale endpoint without parsing it during ownership acquisition](../../../../apps/daemon/test/daemon-ownership.test.ts#L127) | Windows only |
| [refuses an existing endpoint with a public DACL before removing it at startup](../../../../apps/daemon/test/daemon-ownership.test.ts#L134) | Windows only |
| [keeps the namespace lock generation stable while ownership remains held](../../../../apps/daemon/test/daemon-ownership.test.ts#L144) | Windows only |
| [retries a short sharing conflict on the lifetime lock without reporting owner_running](../../../../apps/daemon/test/daemon-ownership.test.ts#L151) | Windows only |
| [refuses a contender while the owner is SIGSTOP-paused](../../../../apps/daemon/test/daemon-ownership.test.ts#L162) | `paused_owner_and_abrupt_death` |
| [covers custom stores, canonical aliases and ancestor/descendant overlaps across namespaces](../../../../apps/daemon/test/daemon-ownership.test.ts#L170) | `contenders_ledger_and_dynamic_roots` |
| [owns session directories on first use, keeps them addressable after restart and ignores store permissions](../../../../apps/daemon/test/daemon-ownership.test.ts#L183) | `contenders_ledger_and_dynamic_roots` |
| [fences replaced store directories and supports idempotent concurrent release](../../../../apps/daemon/test/daemon-ownership.test.ts#L199) | `fencing_timestamps_and_privacy` |
| [fences admission on store-lock %s without treating it as kernel unlock](../../../../apps/daemon/test/daemon-ownership.test.ts#L207) | `fencing_timestamps_and_privacy` |
| [keeps pinned lock files fresh so temp reapers cannot fence a long-lived owner](../../../../apps/daemon/test/daemon-ownership.test.ts#L220) | `fencing_timestamps_and_privacy`, `advisory_probe_and_hourly_refresh` |
| [refuses unsafe runtime, root permissions and symlinked lock files without altering them](../../../../apps/daemon/test/daemon-ownership.test.ts#L243) | `fencing_timestamps_and_privacy` |
| [uses an existing nonempty directory as an isolated target without touching its files](../../../../apps/daemon/test/daemon-ownership.test.ts#L257) | `fencing_timestamps_and_privacy` |
| [keeps principal strings stable and supports idempotent concurrent release](../../../../apps/daemon/test/daemon-ownership.test.ts#L263) | `advisory_probe_and_hourly_refresh` |
| [rejects isolated agent/runtime symlinks that escape the fixture even with no custom stores](../../../../apps/daemon/test/daemon-ownership.test.ts#L270) | `fencing_timestamps_and_privacy` |
| [releases kernel lifetime locks on abrupt owner death and never uses a stored PID](../../../../apps/daemon/test/daemon-ownership.test.ts#L279) | `paused_owner_and_abrupt_death` |

## daemon-ipc.test.ts

| TypeScript case | Rust test or exclusion |
| --- | --- |
| [authenticates native same-UID peers, protects socket permissions and pins the full target](../../../../apps/daemon/test/daemon-ipc.test.ts#L59) | `readiness_and_socket_cleanup` |
| [classifies a vanished native endpoint as unavailable](../../../../apps/daemon/test/daemon-ipc.test.ts#L68) | `interrupted_listener_setup` |
| [replaces a stale endpoint and removes only its owned endpoint when closed](../../../../apps/daemon/test/daemon-ipc.test.ts#L73) | `readiness_and_socket_cleanup` |
| [limits admission to 64 live connections and reuses capacity after a close](../../../../apps/daemon/test/daemon-ipc.test.ts#L86) | `bounded_connections_and_fencing` |
| [rejects a peer UID %s without closing the listener](../../../../apps/daemon/test/daemon-ipc.test.ts#L102) | `unix_authentication_and_delivery` |
| [fails closed when an accepted socket has no native descriptor](../../../../apps/daemon/test/daemon-ipc.test.ts#L116) | `unix_authentication_and_delivery` |
| [receives non-blocking, close-on-exec descriptors from libuv](../../../../apps/daemon/test/daemon-ipc.test.ts#L134) | `unix_authentication_and_delivery` |
| [stops admission and drops existing connections on endpoint %s](../../../../apps/daemon/test/daemon-ipc.test.ts#L149) | `bounded_connections_and_fencing` |
| [closes the native listener when ownership is lost while installing its path watch](../../../../apps/daemon/test/daemon-ipc.test.ts#L174) | `interrupted_listener_setup` |
| [closes the native listener on subscription failure without unlinking a replacement endpoint](../../../../apps/daemon/test/daemon-ipc.test.ts#L182) | `interrupted_listener_setup` |
| [closes an accepted socket if ownership is lost before connection delivery](../../../../apps/daemon/test/daemon-ipc.test.ts#L194) | `unix_authentication_and_delivery` |
| [does not unlink a live endpoint and rejects a symlink or a public socket](../../../../apps/daemon/test/daemon-ipc.test.ts#L214) | `readiness_and_socket_cleanup` |
| [rejects overlong endpoints before bind, without silently switching to TCP or another directory](../../../../apps/daemon/test/daemon-ipc.test.ts#L225) | `path_length_boundary` |
| [binds the actual platform socket-length boundary and checks the kernel peer UID](../../../../apps/daemon/test/daemon-ipc.test.ts#L231) | `path_length_boundary`, `bounded_connections_and_fencing` |
| [keeps separate diagnostic files bounded](../../../../apps/daemon/test/daemon-ipc.test.ts#L248) | C5 supervisor logs |
| [rejects forged readiness, early exits and readiness timeouts without trusting PID or files](../../../../apps/daemon/test/daemon-ipc.test.ts#L256) | `readiness_and_socket_cleanup` |
| [survives launcher/client exit, retains shared launch environment and requires live readiness](../../../../apps/daemon/test/daemon-ipc.test.ts#L269) | C5 detached supervisor |
| [gives synthetic server fixtures real namespace ownership and a fresh stamp before rebinding](../../../../apps/daemon/test/daemon-ipc.test.ts#L290) | Windows only |
| [publishes a private endpoint and authenticates listen, connect and readiness](../../../../apps/daemon/test/daemon-ipc.test.ts#L306) | Windows only |
| [preserves absent and stale endpoint codes](../../../../apps/daemon/test/daemon-ipc.test.ts#L321) | Windows only |
| [refuses to replace a live authenticated endpoint](../../../../apps/daemon/test/daemon-ipc.test.ts#L331) | Windows only |
| [never contacts an abandoned pipe when the lifetime lock is free, absent or reclaimed for startup](../../../../apps/daemon/test/daemon-ipc.test.ts#L337) | Windows only |
| [refuses a non-elevated client before opening an elevated daemon pipe](../../../../apps/daemon/test/daemon-ipc.test.ts#L359) | Windows only |
| [does not mistake another shared client probe for a daemon lifetime lock](../../../../apps/daemon/test/daemon-ipc.test.ts#L370) | Windows only |
| [rejects a held lifetime lock with an endpoint from an earlier generation without touching its pipe](../../../../apps/daemon/test/daemon-ipc.test.ts#L381) | Windows only |
| [treats endpoint version %s as stale without connecting](../../../../apps/daemon/test/daemon-ipc.test.ts#L396) | Windows only |
| [treats a vanished %s during the pin recheck as stale without connecting](../../../../apps/daemon/test/daemon-ipc.test.ts#L404) | Windows only |
| [unlinks its endpoint before closing the pipe and retains the pipe until all lock handles close](../../../../apps/daemon/test/daemon-ipc.test.ts#L420) | Windows only |
| [keeps a fenced pipe bound after an owned directory replacement until ownership releases its locks](../../../../apps/daemon/test/daemon-ipc.test.ts#L438) | Windows only |
| [allows an elevated client to attach to a non-elevated daemon](../../../../apps/daemon/test/daemon-ipc.test.ts#L459) | Windows only |
| [keeps the first listener usable when two calls bind concurrently for the same owner](../../../../apps/daemon/test/daemon-ipc.test.ts#L466) | Windows only |
| [rejects a client with a wrong secret without closing the listener](../../../../apps/daemon/test/daemon-ipc.test.ts#L474) | Windows only |
| [rejects endpoint files readable by other accounts](../../../../apps/daemon/test/daemon-ipc.test.ts#L484) | Windows only |
| [rejects an invalid %s endpoint without deleting it](../../../../apps/daemon/test/daemon-ipc.test.ts#L491) | Windows only |
| [fences the listener and authenticated connections on endpoint %s](../../../../apps/daemon/test/daemon-ipc.test.ts#L508) | Windows only |
| [counts pending handshakes toward the 64 connection cap and recovers capacity](../../../../apps/daemon/test/daemon-ipc.test.ts#L524) | Windows only |
| [receives and acknowledges detached readiness over the overlapped fd 3 channel](../../../../apps/daemon/test/daemon-ipc.test.ts#L538) | Windows only |

## lock.test.ts

| TypeScript case | Rust test or exclusion |
| --- | --- |
| [contains an asynchronous heartbeat compromise and exposes it to the caller](../../../../apps/daemon/test/lock.test.ts#L15) | `local_lock_heartbeat_and_replacement` |
| [turns a heartbeat compromise into an awaited operation failure](../../../../apps/daemon/test/lock.test.ts#L34) | `local_lock_heartbeat_and_replacement` |
| [fences a heartbeat after a replacement lock is released](../../../../apps/daemon/test/lock.test.ts#L51) | `local_lock_heartbeat_and_replacement` |

## daemon-admission.test.ts

| TypeScript case | Rust test or exclusion |
| --- | --- |
| [forgets a withdrawn undispatched request on disk so the same ID is admitted fresh](../../../../apps/daemon/test/daemon-admission.test.ts#L61) | `outcomes_and_identity` |
| [keeps a resubmission that arrives before the withdrawn submission settles](../../../../apps/daemon/test/daemon-admission.test.ts#L75) | `settling_withdrawal_keeps_resubmission`, `outcomes_and_identity` |
| [keeps an indeterminate outcome when withdrawal comes after dispatch intent](../../../../apps/daemon/test/daemon-admission.test.ts#L90) | `outcomes_and_identity` |
| [routes admission maintenance to its submitter once without replacing dispatch publication](../../../../apps/daemon/test/daemon-admission.test.ts#L97) | `maintenance_and_fenced_preparation`, `maintenance_commits_and_tombstones` |
| [commits maintenance but leaves no request identity when pre-admission resync interrupts](../../../../apps/daemon/test/daemon-admission.test.ts#L115) | `maintenance_commits_and_tombstones` |
| [commits intent, dispatch and sanitized outcome in order before returning](../../../../apps/daemon/test/daemon-admission.test.ts#L135) | `outcomes_and_identity` |
| [joins identical live retries, strips unknown fields and retains the result across controllers](../../../../apps/daemon/test/daemon-admission.test.ts#L151) | `capacity_duplicates_and_lanes` |
| [rejects changed payload, principal, operation and session for a live request ID](../../../../apps/daemon/test/daemon-admission.test.ts#L165) | `capacity_duplicates_and_lanes` |
| [bounds live duplicate waiters and gives each caller its own committed response](../../../../apps/daemon/test/daemon-admission.test.ts#L180) | `capacity_duplicates_and_lanes` |
| [serializes preparation but releases the lane before a dispatched turn completes](../../../../apps/daemon/test/daemon-admission.test.ts#L194) | `capacity_duplicates_and_lanes` |
| [allows another session and host lane to proceed during session preparation](../../../../apps/daemon/test/daemon-admission.test.ts#L213) | `capacity_duplicates_and_lanes` |
| [rejects a second dispatch and revokes a leaked dispatch permit](../../../../apps/daemon/test/daemon-admission.test.ts#L224) | `outcomes_and_identity` |
| [explicitly rejects an unwired broker without marking dispatch or resolving an interaction](../../../../apps/daemon/test/daemon-admission.test.ts#L238) | `pending_failure_and_retained_intents` |
| [reports undispatched failure messages and hides ambiguous effect diagnostics](../../../../apps/daemon/test/daemon-admission.test.ts#L248) | `outcomes_and_identity` |
| [records a failed asynchronous outcome without blocking subsequent admission](../../../../apps/daemon/test/daemon-admission.test.ts#L258) | `pending_failure_and_retained_intents` |
| [rejects invalid correlated results rather than recording a false success](../../../../apps/daemon/test/daemon-admission.test.ts#L269) | `outcomes_and_identity` |
| [never dispatches retained intent or dispatch ambiguity without an active local handler](../../../../apps/daemon/test/daemon-admission.test.ts#L281) | `pending_failure_and_retained_intents`, `outcomes_and_identity` |
| [returns recovered outcomes without replaying effects](../../../../apps/daemon/test/daemon-admission.test.ts#L292) | `persistence_boundaries_and_recovery` |
| [bounds pending requests while allowing duplicates and reserved cancellation capacity](../../../../apps/daemon/test/daemon-admission.test.ts#L303) | `capacity_duplicates_and_lanes` |
| [bounds pending encoded bytes and frees capacity after completion](../../../../apps/daemon/test/daemon-admission.test.ts#L316) | `capacity_duplicates_and_lanes` |
| [validates requests, principals and limits without admitting invalid data](../../../../apps/daemon/test/daemon-admission.test.ts#L328) | `outcomes_and_identity` |
| [uses the normalized request captured before the caller mutates its object](../../../../apps/daemon/test/daemon-admission.test.ts#L340) | `capacity_duplicates_and_lanes` |
| [does not publish or dispatch after admission persistence fails at each boundary](../../../../apps/daemon/test/daemon-admission.test.ts#L351) | `persistence_boundaries_and_recovery` |
| [does not invoke an effect after dispatch persistence fails at each boundary](../../../../apps/daemon/test/daemon-admission.test.ts#L361) | `persistence_boundaries_and_recovery` |
| [does not publish success or repeat an effect after outcome persistence fails at each boundary](../../../../apps/daemon/test/daemon-admission.test.ts#L372) | `persistence_boundaries_and_recovery` |
| [rechecks ownership after asynchronous preparation and before dispatch](../../../../apps/daemon/test/daemon-admission.test.ts#L385) | `maintenance_and_fenced_preparation` |
| [atomically clears projections on deletion, keeps the tombstone for retries and prunes it with request history](../../../../apps/daemon/test/daemon-admission.test.ts#L397) | `maintenance_commits_and_tombstones` |
| [passes real failure text through while masking credentials and quoted JSON content](../../../../apps/daemon/test/daemon-admission.test.ts#L424) | `pending_failure_and_retained_intents`, `outcomes_and_identity` |

## ipc-handshake.test.ts

Every case in [ipc-handshake.test.ts](../../../../apps/daemon/test/ipc-handshake.test.ts) tests the secret, nonce and proof exchange for named pipes. The TypeScript Unix listener and connector do not call either handshake function. `unix_authentication_and_delivery` tests Unix peer credentials instead.
