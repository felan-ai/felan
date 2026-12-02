# Daemon control store

`ControlStore::open` takes an `Arc<dyn Ownership>`, an `Arc<dyn Protocol>` and `StoreOptions`. It opens `daemon-control/control.sqlite` under the owner's agent directory unless the caller supplies another owned directory. It does not derive a directory from the environment, acquire a daemon lock or start a daemon.

The caller implements `Ownership` with the current daemon lease. `canonical_path` resolves existing ancestors of prospective paths. `assert_owns_path` also checks the lease and store roots. `watch_path` registers a path identity with that lease until the guard drops. On Windows the owner checks the principal of opened files and protects newly created store directories.

The `Protocol` methods correspond to `parseClientEnvelope`, `parseServerEnvelope` for a known operation, `parseInteraction` and `validateInteractionAnswer`. Return the normalized JSON values, not the unparsed inputs. The store uses them when it checks request identity, stores answers and repairs restored rows. Product code does not invoke Node.

After reopening, call `own_persisted_roots`, then check `needs_recovery`. Pass the records from `held_runs` to `recover` when the daemon can continue those runs. A failed uncertain commit fences the handle. Close it and settle writers before reopening.

## Reference tests

`cargo test -p felan-store` compares operations, errors, raw rows, schema text and live pragmas with the built TypeScript implementation. The tests use private temporary directories and do not acquire a daemon lock. The protocol adapter in `tests/protocol.mjs` delegates to the reference parsers. The live comparisons print a skip reason if Node or the TypeScript build is absent. The remote transaction test also runs against `tests/reference/remote.json` without Node.

`tests/export-schemas.mjs` exports the private control row schemas and the held-run schema from the built daemon. Interaction validation also uses the checked-in version 1 contract. The store does not depend on other product crates besides `felan-json`.
