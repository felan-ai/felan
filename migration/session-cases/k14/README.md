# Live model catalog cases

The k7b cases check login against a Radius alias configured in `models.json`. The fixture seeds a cached model and serves the alias's `/v1/config` on loopback. On success, the existing session gets a `catalog.updated` frame when the new credential makes its cached model available. The next session sees the new model. A failed request keeps the cached model and reports a warning in the completed setup job. An empty `PI_OFFLINE` value prevents the request and leaves the cache in use.

Felan does not set Pi's `catalogBaseUrl` option. A daemon scenario cannot point the public shard request at loopback through `models.json`. The Rust daemon tests use an injected loopback shard URL and a fixed clock to check the four-hour cache window, retries, failure publication and the configured OpenRouter account endpoint. The tests also hold a Radius reply open while a newer refresh supersedes it. The daemon has no periodic catalog timer.

To record a case that has no reference yet, run `node migration/session-cases/k14/record.mjs <case>` from the worktree root with Node 22.23.4 and the existing TypeScript build. The recorder runs each selected case twice and never overwrites a reference. Check for any running comparison before launching one. Use the same filter to check either daemon:

```sh
export FELAN_COMPARE_HOST=k7b
export FELAN_COMPARE_ONLY=catalog-refresh-login,catalog-refresh-failure,catalog-refresh-offline
ps -Ao pid,comm,args | grep -E '[s]ession-compare/run\.mjs|[s]ession-cases/(k10|k12|k14)/record\.mjs'
node migration/tools/session-compare/run.mjs compare --daemon ts
ps -Ao pid,comm,args | grep -E '[s]ession-compare/run\.mjs|[s]ession-cases/(k10|k12|k14)/record\.mjs'
node migration/tools/session-compare/run.mjs compare --daemon-cmd /absolute/path/to/release/felan-daemon
```
