# Glossary

Each term of the original, its meaning, and its name in Rust. Add a row when a task introduces a term. Use the same Rust name everywhere.

| Term | Meaning | Rust name |
| --- | --- | --- |
| Daemon target | Which daemon a process addresses: `production`, `isolated` with an explicit directory and namespace ID, or `trial` with a Felan directory chosen through `FELAN_RUST_TRIAL_HOME` (ADR-039) | `felan_daemon::target::DaemonTarget` |
| Namespace | Identity of one daemon's runtime directory and stores | `namespace_id` |
| Daemon identity | Namespace ID, instance ID, agent directory and root set that attach and control requests pin | `felan_protocol::DaemonIdentity` |
| Agent directory | Directory with `auth.json`, `models.json`, `settings.json`, sessions and control state | `agent_dir` |
| Root session | A session created by a client. It owns its child sessions, processes and extension storage. | `root` |
| Child session, execution | A subagent run under a root session | `Execution` |
| Run | One admitted stretch of agent work from a prompt, steer, follow-up or command | `Run`, `run_id` |
| Turn | One model request and the tool calls it produces, inside a run | `Turn` |
| Envelope | One protocol frame: client request, server response or server notification | `ClientEnvelope`, `ServerEnvelope` |
| Operation | A named client request such as `prompt` or `sessions.create` | `Operation` |
| Admission | Validating, authorizing and ordering a request before it has effects | `felan_daemon::admission` |
| Registry | In-memory owner of live sessions, runs, workers and interactions | `felan_daemon::registry` |
| Projection | The client-facing view of a session built from engine events | `SessionProjection` |
| Snapshot | Complete session state sent at attach | `SessionSnapshot` |
| Revision | Counter that orders every meaningful session change | `rev` |
| Text stream | Unrevisioned assistant or thinking text deltas with code point offsets | `TextStreamEvent` |
| Interaction | A question to a person: approval, form, choice | `Interaction` |
| Broker | Arbitrates which client answers an interaction first | `felan_daemon::broker` |
| Control store | SQLite file with sessions, requests, interactions and projections | `felan_store::ControlStore` |
| Transcript | Pi-format JSONL file with a session's entries | `felan_session::Transcript` |
| Entry | One line of a transcript: message, model change, compaction, label and others | `SessionEntry` |
| AgentRuntime | I/O boundary for extensions: exec, shell, files, scoped storage, processes | `felan_runtime::AgentRuntime` |
| Extension | A feature package that registers tools, commands and hooks | `felan_engine::Extension` |
| Hook | An event an extension subscribes to, such as `tool_call` or `context` | `felan_engine::hooks` |
| Service | A host capability an extension requires, such as Secrets or Sessions | `felan_engine::services` |
| Service provider | Host code that supplies a service | provider traits in `felan_daemon::provider` |
| Host config | `host.json`: services, extensions and policy for one host | `felan_daemon::host_config::HostConfig` |
| Model reference | `provider/id` naming a model | `felan_models::ModelReference` |
| Stream function | Sends one request to a model and yields streaming events | `felan_models::StreamFn` |
| Scripted provider | Test model server that replays scripted responses and records requests | `migration/tools/session-compare` |
