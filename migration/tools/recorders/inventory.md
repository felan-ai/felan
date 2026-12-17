# Recorder source audit before execution

Paths are relative to the repository root. A replay target is a Rust integration-test target, or `lib` for source unit tests. Product assets and generated Rust sources are identified separately when no test directly replays their bytes.

This inventory covers every `.mjs`, `.js`, `.py` and `.sh` under `crates`, crate recording instructions, and checked-in recording inputs and outputs. License files and general documentation are not recordings. The CLI paths are read-only inputs to this audit.

## Recorded outputs

| Data path | Writer | Rust replay targets |
| --- | --- | --- |
| `crates/felan-acp/wire-cases.json` | `felan-acp/record` | `felan-acp/wire` |
| `crates/felan-agent/tests/cases.json` | `felan-agent/tests/generate` | `felan-agent/parity` |
| `crates/felan-agent/tests/lifecycle.json` | `felan-agent/tests/generate-lifecycle` | `felan-agent/lifecycle` |
| `crates/felan-agent/tests/tool-cases.json` | `felan-agent/tests/generate-tools` | `felan-agent/nested` |
| `crates/felan-auth/tests/matrix.json` | `felan-auth/tests/generate` | `felan-auth/lib`, `felan-auth/resolve` |
| `crates/felan-catalog/data/catalog.json` | `felan-catalog/scripts/generate` | `felan-catalog/lib`, `felan-catalog/builtin` |
| `crates/felan-catalog/tests/discovery.json` | `felan-catalog/tests/discovery` | `felan-catalog/discovery` |
| `crates/felan-catalog/tests/federation-auth.json` | `felan-catalog/tests/record-federation-auth` | `felan-catalog/registry` |
| `crates/felan-catalog/tests/legacy-radius.json` | `felan-catalog/tests/legacy-radius` | `felan-catalog/legacy_radius`, `felan-auth/legacy_radius` |
| `crates/felan-catalog/tests/scope.json` | `felan-catalog/tests/scope` | `felan-catalog/lib`, `felan-catalog/resolver` |
| `crates/felan-cli/recordings/arguments.json` | `felan-cli/record` | `felan-cli/lib` |
| `crates/felan-cli/recordings/config.json` | `felan-cli/record` | `felan-cli/lib` |
| `crates/felan-cli/recordings/diagnostics.json` | `felan-cli/record` | `felan-cli/lib` |
| `crates/felan-cli/recordings/errors.json` | `felan-cli/record` | `felan-cli/lib` |
| `crates/felan-cli/recordings/launches.json` | `felan-cli/record` | `felan-cli/lib` |
| `crates/felan-cli/recordings/model-resolution.json` | `felan-cli/record` | `felan-cli/lib` |
| `crates/felan-cli/recordings/savings.json` | `felan-cli/record` | `felan-cli/lib` |
| `crates/felan-client/cases/build-mismatch.json` | `felan-client/record-build-mismatch` | `felan-client/build_mismatch` |
| `crates/felan-client/recordings/frames.json` | `felan-client/record` | `felan-client/socket` |
| `crates/felan-client/recordings/helpers.json` | `felan-client/record` | `felan-client/helpers` |
| `crates/felan-client/recordings/reducer.jsonl` | `felan-client/record` | `felan-client/reducer` |
| `crates/felan-client/src/history_join/cases.json` | `felan-client/src/history_join/record` | `felan-client/lib` |
| `crates/felan-compaction/tests/decisions.jsonl` | `felan-compaction/tests/generate` | `felan-compaction/decisions` |
| `crates/felan-compaction/tests/matrix.jsonl` | `felan-compaction/tests/generate` | `felan-compaction/matrix` |
| `crates/felan-compaction/tests/settings.jsonl` | `felan-compaction/tests/generate` | `felan-compaction/decisions` |
| `crates/felan-daemon-bin/src/browser_authorization/environment.json` | `felan-daemon-bin/src/browser_authorization/record-environment` | `felan-daemon-bin/lib` |
| `crates/felan-daemon-bin/src/browser_authorization/reference.json` | `felan-daemon-bin/src/browser_authorization/record` | `felan-daemon-bin/lib` |
| `crates/felan-daemon-bin/tests/setup-dependency-sources.json` | `felan-daemon-bin/tests/setup-dependency-sources` | `felan-daemon-bin/lib` |
| `crates/felan-daemon-bin/tests/shutdown/original.json` | `felan-daemon-bin/tests/shutdown/record` | `felan-daemon-bin/shutdown` |
| `crates/felan-daemon-bin/tests/start-failure.json` | `felan-daemon-bin/tests/start-failure-record` | `felan-daemon-bin/start_failure` |
| `crates/felan-daemon-bin/tests/trial/services.json` | `felan-daemon-bin/tests/trial/record` | `felan-daemon-bin/lib` |
| `crates/felan-daemon/cases/savings/reference.json` | `felan-daemon/cases/savings/record` | `felan-daemon/lib` |
| `crates/felan-daemon/src/provider/local/extension_services/image-provider.json` | `felan-daemon/src/provider/local/extension_services/image-provider` | `felan-daemon/lib` |
| `crates/felan-daemon/src/provider/local/models/radius-alias.json` | `felan-daemon/src/provider/local/models/radius-alias` | `felan-daemon/lib` |
| `crates/felan-daemon/src/provider/local/setup/oauth_page.html` | `felan-daemon/tests/record-oauth-pages` | `felan-daemon/lib` |
| `crates/felan-daemon/src/session_files/html/dark.css` | `felan-daemon/tests/export-template` | None |
| `crates/felan-daemon/src/session_files/html/light.css` | `felan-daemon/tests/export-template` | None |
| `crates/felan-daemon/src/session_files/html/system.css` | `felan-daemon/tests/export-template` | None |
| `crates/felan-daemon/src/session_files/html/template.html` | `felan-daemon/tests/export-template` | `felan-daemon/lib` |
| `crates/felan-daemon/tests/agent-environment/cases.json` | `felan-daemon/tests/agent-environment/record` | `felan-daemon/lib` |
| `crates/felan-daemon/tests/broker/reference.json` | `felan-daemon/tests/broker/record` | `felan-daemon/lib` |
| `crates/felan-daemon/tests/executions/page-reference.json` | `felan-daemon/cases/record-execution-pages` | `felan-daemon/lib` |
| `crates/felan-daemon/tests/export-usage.json` | `felan-daemon/tests/export-template` | `felan-daemon/lib` |
| `crates/felan-daemon/tests/fixtures/oauth-callback-pages.json` | `felan-daemon/tests/record-oauth-pages` | `felan-daemon/lib` |
| `crates/felan-daemon/tests/host_voice/availability.json` | `felan-daemon/tests/host_voice/availability-record` | `felan-daemon/host_voice` |
| `crates/felan-daemon/tests/host_voice/reference.json` | `felan-daemon/tests/host_voice/record` | `felan-daemon/host_voice` |
| `crates/felan-daemon/tests/host_voice/route-deadline.json` | `felan-daemon/tests/host_voice/record-route-deadline` | `felan-daemon/lib` |
| `crates/felan-daemon/tests/prompt-order.json` | `felan-daemon/tests/record-prompt-order` | `felan-daemon/lib` |
| `crates/felan-daemon/tests/reference.json` | `felan-daemon/tests/oracle` | `felan-daemon/admission`, `felan-daemon/lib`, `felan-daemon/projection`, `felan-daemon/unix` |
| `crates/felan-daemon/tests/ui_vocabulary/reference.json` | `felan-daemon/tests/ui_vocabulary/record` | `felan-daemon/ui_vocabulary` |
| `crates/felan-daemon/tests/voice/config.json` | `felan-daemon/tests/voice/record-config` | `felan-daemon/lib` |
| `crates/felan-engine/src/bash.json` | `felan-engine/tests/generate` | `felan-engine/lib` |
| `crates/felan-engine/tests/oracle.json` | `felan-engine/tests/generate` | `felan-engine/oracle` |
| `crates/felan-engine/tests/retry.json` | `felan-engine/tests/retry` | `felan-engine/lib` |
| `crates/felan-engine/tests/tiers.json` | `felan-engine/tests/generate` | `felan-engine/tiers` |
| `crates/felan-engine/tests/tree.json` | `felan-engine/tests/tree` | `felan-engine/oracle` |
| `crates/felan-ext-antigravity/cases/activation.json` | `felan-ext-antigravity/cases/record` | `felan-ext-antigravity/lib` |
| `crates/felan-ext-antigravity/cases/models.json` | `felan-ext-antigravity/cases/record` | `felan-ext-antigravity/lib` |
| `crates/felan-ext-antigravity/cases/process-group.json` | `felan-ext-antigravity/cases/record` | `felan-ext-antigravity/lib` |
| `crates/felan-ext-antigravity/cases/process.json` | `felan-ext-antigravity/cases/record` | `felan-ext-antigravity/lib` |
| `crates/felan-ext-antigravity/cases/prompt.json` | `felan-ext-antigravity/cases/record` | `felan-ext-antigravity/lib` |
| `crates/felan-ext-antigravity/cases/provider.json` | `felan-ext-antigravity/cases/record` | `felan-ext-antigravity/lib` |
| `crates/felan-ext-antigravity/cases/round-trip.json` | `felan-ext-antigravity/cases/record` | `felan-ext-antigravity/lib` |
| `crates/felan-ext-antigravity/cases/session-files.json` | `felan-ext-antigravity/cases/record` | `felan-ext-antigravity/lib` |
| `crates/felan-ext-antigravity/cases/tool-bridge.json` | `felan-ext-antigravity/cases/record` | `felan-ext-antigravity/lib` |
| `crates/felan-ext-ask-user/src/definition.json` | `felan-ext-ask-user/tests/generate` | `felan-ext-ask-user/parity` |
| `crates/felan-ext-ask-user/tests/fixtures/forms.jsonl` | `felan-ext-ask-user/tests/generate` | `felan-ext-ask-user/parity` |
| `crates/felan-ext-ask-user/tests/fixtures/hostCases.jsonl` | `felan-ext-ask-user/tests/generate` | `felan-ext-ask-user/parity` |
| `crates/felan-ext-ask-user/tests/fixtures/normalization.jsonl` | `felan-ext-ask-user/tests/generate` | `felan-ext-ask-user/parity` |
| `crates/felan-ext-ask-user/tests/fixtures/options.jsonl` | `felan-ext-ask-user/tests/generate` | `felan-ext-ask-user/parity` |
| `crates/felan-ext-ask-user/tests/fixtures/uiCases.jsonl` | `felan-ext-ask-user/tests/generate` | `felan-ext-ask-user/parity` |
| `crates/felan-ext-background-bash/src/tools.json` | `felan-ext-background-bash/tests/reference` | `felan-ext-background-bash/lib` |
| `crates/felan-ext-background-bash/tests/pty-snapshots.json` | `felan-ext-background-bash/tests/pty-reference` | `felan-ext-background-bash/lib` |
| `crates/felan-ext-background-bash/tests/store-outcomes.json` | `felan-ext-background-bash/tests/store-reference` | `felan-ext-background-bash/lib` |
| `crates/felan-ext-browser/src/definition.json` | `felan-ext-browser/tests/generate` | `felan-ext-browser/lib`, `felan-ext-browser/parity` |
| `crates/felan-ext-browser/tests/cases.jsonl` | `felan-ext-browser/tests/generate` | `felan-ext-browser/parity` |
| `crates/felan-ext-browser/tests/helpers.json` | `felan-ext-browser/tests/generate` | `felan-ext-browser/lib` |
| `crates/felan-ext-browser/tests/installer/cases.json` | `felan-ext-browser/tests/installer/record` | `felan-ext-browser/installer` |
| `crates/felan-ext-browser/tests/policies.jsonl` | `felan-ext-browser/tests/generate` | `felan-ext-browser/lib` |
| `crates/felan-ext-claude-code/tests/cli-activation.json` | `felan-ext-claude-code/tests/activation` | `felan-ext-claude-code/parity` |
| `crates/felan-ext-claude-code/tests/cli-auth.json` | `felan-ext-claude-code/tests/auth` | None |
| `crates/felan-ext-claude-code/tests/cli-helper-cases.json` | `felan-ext-claude-code/tests/helper-cases` | None |
| `crates/felan-ext-claude-code/tests/cli-k7b-capture.json` | `felan-ext-claude-code/tests/k7b-record` | None |
| `crates/felan-ext-claude-code/tests/cli-live.json` | `felan-ext-claude-code/tests/live` | None |
| `crates/felan-ext-claude-code/tests/cli-logging.json` | `felan-ext-claude-code/tests/logging` | `felan-ext-claude-code/lib` |
| `crates/felan-ext-claude-code/tests/cli-mcp.json` | `felan-ext-claude-code/tests/mcp` | `felan-ext-claude-code/lib` |
| `crates/felan-ext-claude-code/tests/cli-provider.json` | `felan-ext-claude-code/tests/provider-cli` | `felan-ext-claude-code/lib` |
| `crates/felan-ext-claude-code/tests/cli-query.json` | `felan-ext-claude-code/tests/query` | `felan-ext-claude-code/lib` |
| `crates/felan-ext-claude-code/tests/cli-queue.json` | `felan-ext-claude-code/tests/queue` | None |
| `crates/felan-ext-claude-code/tests/cli-races.json` | `felan-ext-claude-code/tests/races` | None |
| `crates/felan-ext-claude-code/tests/cli-recovery.json` | `felan-ext-claude-code/tests/recovery` | None |
| `crates/felan-ext-claude-code/tests/cli-streams.json` | `felan-ext-claude-code/tests/streams` | None |
| `crates/felan-ext-claude-code/tests/cli-transcript.json` | `felan-ext-claude-code/tests/transcript` | `felan-ext-claude-code/lib` |
| `crates/felan-ext-claude-code/tests/config-cases.json` | `felan-ext-claude-code/tests/config-record` | `felan-ext-claude-code/lib` |
| `crates/felan-ext-claude-code/tests/detection.json` | `felan-ext-claude-code/tests/detect` | `felan-ext-claude-code/lib` |
| `crates/felan-ext-claude-code/tests/history-import.json` | `felan-ext-claude-code/tests/history` | `felan-ext-claude-code/lib` |
| `crates/felan-ext-claude-code/tests/history.json` | `felan-ext-claude-code/tests/history` | `felan-ext-claude-code/lib` |
| `crates/felan-ext-claude-code/tests/model-policy.json` | `felan-ext-claude-code/tests/provider-record` | `felan-ext-claude-code/lib` |
| `crates/felan-ext-claude-code/tests/prompts.json` | `felan-ext-claude-code/tests/prompts` | `felan-ext-claude-code/lib` |
| `crates/felan-ext-claude-code/tests/provider-cases.json` | `felan-ext-claude-code/tests/provider-record` | `felan-ext-claude-code/lib` |
| `crates/felan-ext-claude-code/tests/transcript-rebuild/normalization.txt` | `felan-ext-claude-code/tests/transcript-rebuild/record` | `felan-ext-claude-code/lib` |
| `crates/felan-ext-claude-code/tests/transcript-rebuild/recorded.jsonl` | `felan-ext-claude-code/tests/transcript-rebuild/record` | `felan-ext-claude-code/transcript-rebuild` |
| `crates/felan-ext-codemode/src/catalog.js` | `felan-ext-codemode/record` | `felan-ext-codemode/lib` |
| `crates/felan-ext-codemode/src/definition.json` | `felan-ext-codemode/record` | `felan-ext-codemode/lib` |
| `crates/felan-ext-codemode/src/prelude.js` | `felan-ext-codemode/record` | `felan-ext-codemode/lib` |
| `crates/felan-ext-codemode/tests/cancellation.json` | `felan-ext-codemode/tests/record-cancellation` | `felan-ext-codemode/lib` |
| `crates/felan-ext-codemode/tests/discovery-tools.json` | `felan-ext-codemode/record` | `felan-ext-codemode/lib` |
| `crates/felan-ext-codemode/tests/loadout.json` | `felan-ext-codemode/record` | `felan-ext-codemode/lib` |
| `crates/felan-ext-codemode/tests/original.jsonl` | `felan-ext-codemode/record` | `felan-ext-codemode/lib` |
| `crates/felan-ext-codemode/tests/pending-tools.json` | `felan-ext-codemode/record` | `felan-ext-codemode/lib` |
| `crates/felan-ext-codemode/tests/prompt-tools.json` | `felan-ext-codemode/record` | `felan-ext-codemode/lib` |
| `crates/felan-ext-codemode/tests/tools.json` | `felan-ext-codemode/record` | `felan-ext-codemode/lib` |
| `crates/felan-ext-codex/src/config.json` | `felan-ext-codex/tests/generate` | `felan-ext-codex/lib` |
| `crates/felan-ext-codex/src/patch-definition.json` | `felan-ext-codex/tests/generate` | `felan-ext-codex/lib` |
| `crates/felan-ext-codex/tests/auth.json` | `felan-ext-codex/tests/generate` | `felan-ext-codex/lib` |
| `crates/felan-ext-codex/tests/compaction.json` | `felan-ext-codex/tests/generate` | `felan-ext-codex/lib` |
| `crates/felan-ext-codex/tests/concurrent-add.json` | `felan-ext-codex/tests/generate` | `felan-ext-codex/lib` |
| `crates/felan-ext-codex/tests/config.json` | `felan-ext-codex/tests/generate` | `felan-ext-codex/lib` |
| `crates/felan-ext-codex/tests/images.json` | `felan-ext-codex/tests/generate` | `felan-ext-codex/lib` |
| `crates/felan-ext-codex/tests/patch.json` | `felan-ext-codex/tests/generate` | `felan-ext-codex/lib` |
| `crates/felan-ext-codex/tests/policy.json` | `felan-ext-codex/tests/generate` | `felan-ext-codex/lib` |
| `crates/felan-ext-codex/tests/request.json` | `felan-ext-codex/tests/generate` | `felan-ext-codex/lib` |
| `crates/felan-ext-context-view/tests/registration.json` | `felan-ext-context-view/tests/generate` | `felan-ext-context-view/parity` |
| `crates/felan-ext-context-view/tests/reports.json` | `felan-ext-context-view/tests/generate` | `felan-ext-context-view/lib` |
| `crates/felan-ext-context-view/tests/ui.json` | `felan-ext-context-view/tests/generate` | `felan-ext-context-view/lib` |
| `crates/felan-ext-context/tests/reference.jsonl` | `felan-ext-context/tests/generate` | `felan-ext-context/parity` |
| `crates/felan-ext-discretestack/tests/overlays.json` | `felan-ext-discretestack/tests/record-overlays` | `felan-ext-discretestack/lib` |
| `crates/felan-ext-discretestack/tests/reference.json` | `felan-ext-discretestack/tests/generate` | `felan-ext-discretestack/lib` |
| `crates/felan-ext-felan-api/src/definition.json` | `felan-ext-felan-api/tests/generate` | `felan-ext-felan-api/parity` |
| `crates/felan-ext-felan-api/tests/explicit.json` | `felan-ext-felan-api/tests/generate` | `felan-ext-felan-api/parity` |
| `crates/felan-ext-felan-api/tests/forwarded.json` | `felan-ext-felan-api/tests/generate` | `felan-ext-felan-api/parity` |
| `crates/felan-ext-felan-api/tests/registrations.json` | `felan-ext-felan-api/tests/generate` | `felan-ext-felan-api/parity` |
| `crates/felan-ext-felan-api/tests/requests.json` | `felan-ext-felan-api/tests/generate` | `felan-ext-felan-api/parity` |
| `crates/felan-ext-felan-api/tests/requirements.json` | `felan-ext-felan-api/tests/generate` | `felan-ext-felan-api/parity` |
| `crates/felan-ext-felan-api/tests/rotation.json` | `felan-ext-felan-api/tests/generate` | `felan-ext-felan-api/parity` |
| `crates/felan-ext-fusion/src/config.json` | `felan-ext-fusion/tests/generate` | `felan-ext-fusion/lib` |
| `crates/felan-ext-fusion/src/declarations.json` | `felan-ext-fusion/tests/generate` | `felan-ext-fusion/lib` |
| `crates/felan-ext-fusion/src/ui.json` | `felan-ext-fusion/tests/generate` | `felan-ext-fusion/lib` |
| `crates/felan-ext-fusion/tests/boundaries.json` | `felan-ext-fusion/tests/generate` | `felan-ext-fusion/lib` |
| `crates/felan-ext-fusion/tests/config.json` | `felan-ext-fusion/tests/generate` | `felan-ext-fusion/lib` |
| `crates/felan-ext-fusion/tests/defaults.json` | `felan-ext-fusion/tests/generate` | `felan-ext-fusion/lib` |
| `crates/felan-ext-fusion/tests/reviews.json` | `felan-ext-fusion/tests/generate` | `felan-ext-fusion/lib` |
| `crates/felan-ext-fusion/tests/scenarios.json` | `felan-ext-fusion/tests/generate` | `felan-ext-fusion/lib` |
| `crates/felan-ext-fusion/tests/session.json` | `felan-ext-fusion/tests/generate` | `felan-ext-fusion/lib` |
| `crates/felan-ext-insights/assets/favicon.txt` | `felan-ext-insights/tests/generate` | `felan-ext-insights/lib` |
| `crates/felan-ext-insights/assets/report.css` | `felan-ext-insights/tests/generate` | `felan-ext-insights/lib` |
| `crates/felan-ext-insights/assets/report.js` | `felan-ext-insights/tests/generate` | `felan-ext-insights/lib` |
| `crates/felan-ext-insights/tests/fixtures/extension.json` | `felan-ext-insights/tests/generate` | `felan-ext-insights/lib` |
| `crates/felan-ext-insights/tests/fixtures/pure.json` | `felan-ext-insights/tests/pure` | `felan-ext-insights/lib` |
| `crates/felan-ext-markitdown/src/probe.pdf` | `felan-ext-markitdown/tests/installer/generate` | `felan-ext-markitdown/lib`, `felan-ext-markitdown/support` |
| `crates/felan-ext-markitdown/tests/bytes/recorded.json` | `felan-ext-markitdown/tests/bytes/generate` | `felan-ext-markitdown/lib` |
| `crates/felan-ext-markitdown/tests/installer/recorded.json` | `felan-ext-markitdown/tests/installer/generate` | `felan-ext-markitdown/lib` |
| `crates/felan-ext-markitdown/tests/recorded.jsonl` | `felan-ext-markitdown/tests/generate` | `felan-ext-markitdown/parity` |
| `crates/felan-ext-mcp/src/parameters.json` | `felan-ext-mcp/tests/generate` | `felan-ext-mcp/lib` |
| `crates/felan-ext-mcp/tests/fixtures/authorization.json` | `felan-ext-mcp/tests/generate` | `felan-ext-mcp/lib` |
| `crates/felan-ext-mcp/tests/fixtures/credentials.json` | `felan-ext-mcp/tests/generate` | `felan-ext-mcp/lib` |
| `crates/felan-ext-mcp/tests/fixtures/extension.json` | `felan-ext-mcp/tests/generate` | `felan-ext-mcp/lib` |
| `crates/felan-ext-mcp/tests/fixtures/redirects.json` | `felan-ext-mcp/tests/record-redirects` | `felan-ext-mcp/lib` |
| `crates/felan-ext-mcp/tests/fixtures/streamable.json` | `felan-ext-mcp/tests/record-streamable` | `felan-ext-mcp/lib` |
| `crates/felan-ext-memory/tests/artifacts.json` | `felan-ext-memory/tests/artifacts-oracle` | `felan-ext-memory/artifacts` |
| `crates/felan-ext-memory/tests/control.json` | `felan-ext-memory/tests/control-oracle` | `felan-ext-memory/lib`, `felan-ext-memory/processing` |
| `crates/felan-ext-memory/tests/coordinator.json` | `felan-ext-memory/tests/coordinator-oracle` | `felan-ext-memory/coordinator` |
| `crates/felan-ext-memory/tests/history.json` | `felan-ext-memory/tests/history-oracle` | `felan-ext-memory/history` |
| `crates/felan-ext-memory/tests/lease.json` | `felan-ext-memory/tests/lease-oracle` | `felan-ext-memory/lease` |
| `crates/felan-ext-memory/tests/lifecycle.json` | `felan-ext-memory/tests/lifecycle-oracle` | `felan-ext-memory/lib`, `felan-ext-memory/lifecycle` |
| `crates/felan-ext-memory/tests/processing.json` | `felan-ext-memory/tests/processing-oracle` | `felan-ext-memory/processing` |
| `crates/felan-ext-memory/tests/project.json` | `felan-ext-memory/tests/project-oracle` | `felan-ext-memory/project` |
| `crates/felan-ext-memory/tests/scheduler.json` | `felan-ext-memory/tests/scheduler-oracle` | `felan-ext-memory/lib`, `felan-ext-memory/processing` |
| `crates/felan-ext-memory/tests/store.json` | `felan-ext-memory/tests/store-oracle` | `felan-ext-memory/store` |
| `crates/felan-ext-model-tools/src/definitions.json` | `felan-ext-model-tools/tests/generate` | `felan-ext-model-tools/lib`, `felan-ext-model-tools/parity` |
| `crates/felan-ext-model-tools/tests/cases.jsonl` | `felan-ext-model-tools/tests/generate` | `felan-ext-model-tools/parity` |
| `crates/felan-ext-model-tools/tests/formats.json` | `felan-ext-model-tools/tests/generate` | `felan-ext-model-tools/lib` |
| `crates/felan-ext-output-style/src/concise.md` | `felan-ext-output-style/tests/generate` | `felan-ext-output-style/parity` |
| `crates/felan-ext-output-style/src/explanatory.md` | `felan-ext-output-style/tests/generate` | `felan-ext-output-style/parity` |
| `crates/felan-ext-output-style/tests/reference.json` | `felan-ext-output-style/tests/generate` | `felan-ext-output-style/parity` |
| `crates/felan-ext-powerline/tests/recorded.json` | `felan-ext-powerline/tests/generate` | `felan-ext-powerline/lib`, `felan-ext-powerline/parity` |
| `crates/felan-ext-prewalk/src/definitions.json` | `felan-ext-prewalk/tests/generate` | `felan-ext-prewalk/lib` |
| `crates/felan-ext-prewalk/src/prompts.json` | `felan-ext-prewalk/tests/generate` | `felan-ext-prewalk/lib` |
| `crates/felan-ext-prewalk/src/questions.json` | `felan-ext-prewalk/tests/generate` | `felan-ext-prewalk/lib` |
| `crates/felan-ext-prewalk/tests/arming.json` | `felan-ext-prewalk/tests/generate` | `felan-ext-prewalk/lib` |
| `crates/felan-ext-prewalk/tests/cancellations.json` | `felan-ext-prewalk/tests/generate` | `felan-ext-prewalk/lib` |
| `crates/felan-ext-prewalk/tests/evidence.json` | `felan-ext-prewalk/tests/generate` | `felan-ext-prewalk/lib` |
| `crates/felan-ext-prewalk/tests/lifecycle.json` | `felan-ext-prewalk/tests/generate` | `felan-ext-prewalk/lib` |
| `crates/felan-ext-prewalk/tests/profiles.json` | `felan-ext-prewalk/tests/generate` | `felan-ext-prewalk/lib` |
| `crates/felan-ext-prewalk/tests/reductions.json` | `felan-ext-prewalk/tests/generate` | `felan-ext-prewalk/lib` |
| `crates/felan-ext-prompt-history/tests/oracle.json` | `felan-ext-prompt-history/tests/generate` | `felan-ext-prompt-history/support` |
| `crates/felan-ext-rtk-optimizer/tests/compact-oracle.json` | `felan-ext-rtk-optimizer/tests/compact-oracle` | `felan-ext-rtk-optimizer/lib` |
| `crates/felan-ext-rtk-optimizer/tests/oracle.jsonl` | `felan-ext-rtk-optimizer/tests/generate` | `felan-ext-rtk-optimizer/lib` |
| `crates/felan-ext-rtk-optimizer/tests/runtime-cases.json` | `felan-ext-rtk-optimizer/tests/runtime-record` | `felan-ext-rtk-optimizer/runtime_replay` |
| `crates/felan-ext-session-compaction/src/config.json` | `felan-ext-session-compaction/tests/generate` | `felan-ext-session-compaction/lib` |
| `crates/felan-ext-session-compaction/src/definition.json` | `felan-ext-session-compaction/tests/generate` | `felan-ext-session-compaction/lib`, `felan-ext-session-compaction/registration` |
| `crates/felan-ext-session-compaction/tests/cache_cases.json` | `felan-ext-session-compaction/tests/cache_oracle` | `felan-ext-session-compaction/cache_replay` |
| `crates/felan-ext-session-compaction/tests/expiry_cases.json` | `felan-ext-session-compaction/tests/cache_oracle` | `felan-ext-session-compaction/expiry_replay` |
| `crates/felan-ext-session-compaction/tests/hook-fixture.json.gz` | `felan-ext-session-compaction/tests/hook-generate` | `felan-ext-session-compaction/hook_replay` |
| `crates/felan-ext-session-compaction/tests/prune_cases.json` | `felan-ext-session-compaction/tests/cache_oracle` | `felan-ext-session-compaction/prune_replay` |
| `crates/felan-ext-session-compaction/tests/recall.json` | `felan-ext-session-compaction/tests/generate` | `felan-ext-session-compaction/lib`, `felan-ext-session-compaction/registration` |
| `crates/felan-ext-session-compaction/tests/registrations.json` | `felan-ext-session-compaction/tests/generate` | `felan-ext-session-compaction/registration` |
| `crates/felan-ext-session-compaction/tests/summary.json` | `felan-ext-session-compaction/tests/generate` | `felan-ext-session-compaction/lib` |
| `crates/felan-ext-session-title/tests/behavior.jsonl` | `felan-ext-session-title/tests/generate` | `felan-ext-session-title/parity` |
| `crates/felan-ext-session-title/tests/registration.json` | `felan-ext-session-title/tests/generate` | `felan-ext-session-title/parity` |
| `crates/felan-ext-session-title/tests/terminal.jsonl` | `felan-ext-session-title/tests/generate` | `felan-ext-session-title/parity` |
| `crates/felan-ext-subagents/src/bundled.json` | `felan-ext-subagents/tests/generate` | `felan-ext-subagents/lib` |
| `crates/felan-ext-subagents/src/discovery.json` | `felan-ext-subagents/tests/generate` | `felan-ext-subagents/lib` |
| `crates/felan-ext-subagents/src/registration.json` | `felan-ext-subagents/tests/generate` | `felan-ext-subagents/lib` |
| `crates/felan-ext-subagents/tests/catalog.json` | `felan-ext-subagents/tests/generate` | `felan-ext-subagents/lib` |
| `crates/felan-ext-subagents/tests/routing.json` | `felan-ext-subagents/tests/generate` | `felan-ext-subagents/lib` |
| `crates/felan-ext-subagents/tests/savings.json` | `felan-ext-subagents/tests/savings` | `felan-ext-subagents/lib` |
| `crates/felan-ext-subagents/tests/tools.json` | `felan-ext-subagents/tests/generate` | `felan-ext-subagents/lib` |
| `crates/felan-ext-tasks/src/controls.json` | `felan-ext-tasks/tests/generate` | `felan-ext-tasks/lib` |
| `crates/felan-ext-tasks/src/definitions.json` | `felan-ext-tasks/tests/generate` | `felan-ext-tasks/lib` |
| `crates/felan-ext-tasks/tests/graph.json` | `felan-ext-tasks/tests/generate` | `felan-ext-tasks/oracle` |
| `crates/felan-ext-tasks/tests/invalid-actions.json` | `felan-ext-tasks/tests/generate` | `felan-ext-tasks/portable` |
| `crates/felan-ext-tasks/tests/page-digests.json` | `felan-ext-tasks/tests/generate` | `felan-ext-tasks/oracle` |
| `crates/felan-ext-tasks/tests/publication.json` | `felan-ext-tasks/tests/generate` | `felan-ext-tasks/oracle`, `felan-ext-tasks/portable` |
| `crates/felan-ext-tasks/tests/storage.json` | `felan-ext-tasks/tests/generate` | `felan-ext-tasks/lib` |
| `crates/felan-ext-tasks/tests/ui.json` | `felan-ext-tasks/tests/generate` | `felan-ext-tasks/oracle` |
| `crates/felan-ext-web-access/src/definitions.json` | `felan-ext-web-access/tests/generate` | `felan-ext-web-access/lib` |
| `crates/felan-ext-web-access/tests/config.json` | `felan-ext-web-access/tests/generate` | `felan-ext-web-access/lib` |
| `crates/felan-ext-web-access/tests/credentials.json` | `felan-ext-web-access/tests/generate` | `felan-ext-web-access/lib` |
| `crates/felan-ext-web-access/tests/extract/recorded.jsonl` | `felan-ext-web-access/tests/extract/record` | `felan-ext-web-access/extract` |
| `crates/felan-ext-web-access/tests/network/recorded.json` | `felan-ext-web-access/tests/network/record` | `felan-ext-web-access/network` |
| `crates/felan-ext-web-access/tests/providers/matrix.json` | `felan-ext-web-access/tests/providers/generate` | `felan-ext-web-access/providers` |
| `crates/felan-ext-web-access/tests/tool_cases/recorded.json` | `felan-ext-web-access/tests/tools` | `felan-ext-web-access/tool_cases` |
| `crates/felan-extension/tests/bindings.json` | `felan-extension/tests/generate` | `felan-extension/bindings` |
| `crates/felan-extension/tests/hooks.json` | `felan-extension/tests/generate` | `felan-extension/oracle` |
| `crates/felan-extension/tests/namespaces.json` | `felan-extension/tests/generate` | `felan-extension/namespaces` |
| `crates/felan-extension/tests/pi.json` | `felan-extension/tests/generate` | `felan-extension/oracle` |
| `crates/felan-json/tests/fixtures/stringify.jsonl` | `felan-json/tests/fixtures/generate` | `felan-json/stringify` |
| `crates/felan-models-anthropic/tests/federation.json` | `felan-models-anthropic/tests/record-federation` | `felan-models-anthropic/federation` |
| `crates/felan-models-anthropic/tests/matrix.json` | `felan-models-anthropic/tests/generate` | `felan-models-anthropic/matrix` |
| `crates/felan-models-anthropic/tests/platform.json` | `felan-models-anthropic/tests/generate` | `felan-models-anthropic/matrix` |
| `crates/felan-models-bedrock/tests/matrix.jsonl` | `felan-models-bedrock/tests/generate` | `felan-models-bedrock/lib` |
| `crates/felan-models-classifiers/tests/llama.jsonl` | `felan-models-classifiers/tests/record` | `felan-models-classifiers/matrix`, `felan-daemon/lib` |
| `crates/felan-models-classifiers/tests/matrix.jsonl` | `felan-models-classifiers/tests/record` | `felan-models-classifiers/matrix`, `felan-daemon/lib` |
| `crates/felan-models-google/tests/matrix.jsonl` | `felan-models-google/tests/generate` | `felan-models-google/lib` |
| `crates/felan-models-llama/cases/recorded.jsonl` | `felan-models-llama/cases/record` | `felan-models-llama/recorded`, `felan-daemon/lib` |
| `crates/felan-models-mistral/tests/matrix.jsonl` | `felan-models-mistral/tests/record` | `felan-models-mistral/matrix` |
| `crates/felan-models-mistral/tests/platform.json` | `felan-models-mistral/tests/record` | `felan-models-mistral/matrix` |
| `crates/felan-models-pi-messages/tests/matrix.jsonl` | `felan-models-pi-messages/tests/record` | `felan-models-pi-messages/matrix`, `felan-models-pi-messages/lib`, `felan-daemon/lib` |
| `crates/felan-models-pi-messages/tests/platform.json` | `felan-models-pi-messages/tests/record` | `felan-models-pi-messages/matrix` |
| `crates/felan-models-responses/tests/connection-errors.json` | `felan-models-responses/tests/generate-connection-errors` | `felan-models-responses/connection_errors` |
| `crates/felan-models-responses/tests/matrix.json` | `felan-models-responses/tests/generate` | `felan-models-responses/matrix`, `felan-models-responses/connection_errors`, `felan-models-responses/dns_errors` |
| `crates/felan-models-responses/tests/platform.json` | `felan-models-responses/tests/generate` | `felan-models-responses/matrix` |
| `crates/felan-models-responses/tests/websocket-worker.json` | `felan-models-responses/tests/generate-websocket` | `felan-models-responses/websocket` |
| `crates/felan-models-responses/tests/websocket.json` | `felan-models-responses/tests/generate-websocket` | `felan-models-responses/websocket` |
| `crates/felan-models/src/models.schema.json` | `felan-models/tests/generate-registry` | `felan-models/registry` |
| `crates/felan-models/tests/matrix.json` | `felan-models/tests/generate` | `felan-models/matrix` |
| `crates/felan-models/tests/pi-usage.json` | `felan-models/tests/generate` | `felan-models/matrix` |
| `crates/felan-models/tests/platform.json` | `felan-models/tests/generate` | `felan-models/matrix` |
| `crates/felan-models/tests/registry.json` | `felan-models/tests/generate-registry` | `felan-models/registry` |
| `crates/felan-remote/tests/fixtures/content.json` | `felan-remote/tests/generate-content` | `felan-remote/exchange` |
| `crates/felan-remote/tests/fixtures/exchange.json` | `felan-remote/tests/generate` | `felan-remote/exchange`, `felan-remote/lib` |
| `crates/felan-remote/tests/fixtures/gaps.json` | `felan-remote/tests/generate-gaps`, `felan-remote/tests/generate` | `felan-remote/exchange`, `felan-remote/lib` |
| `crates/felan-session/tests/fixtures/all-projects.json` | `felan-session/tests/generate` | `felan-session/parity` |
| `crates/felan-session/tests/fixtures/before-branch.json` | `felan-session/tests/generate` | `felan-session/parity` |
| `crates/felan-session/tests/fixtures/before-branch.jsonl` | `felan-session/tests/generate` | `felan-session/parity` |
| `crates/felan-session/tests/fixtures/collision.json` | `felan-session/tests/generate` | `felan-session/parity` |
| `crates/felan-session/tests/fixtures/cross-project.json` | `felan-session/tests/generate` | `felan-session/lib` |
| `crates/felan-session/tests/fixtures/cross.json` | `felan-session/tests/generate` | `felan-session/parity` |
| `crates/felan-session/tests/fixtures/cross.jsonl` | `felan-session/tests/generate` | `felan-session/parity`, `felan-session/lib` |
| `crates/felan-session/tests/fixtures/errors.json` | `felan-session/tests/generate` | `felan-session/parity` |
| `crates/felan-session/tests/fixtures/fork.json` | `felan-session/tests/generate` | `felan-session/parity` |
| `crates/felan-session/tests/fixtures/fork.jsonl` | `felan-session/tests/generate` | `felan-session/parity` |
| `crates/felan-session/tests/fixtures/main.json` | `felan-session/tests/generate` | `felan-session/parity` |
| `crates/felan-session/tests/fixtures/main.jsonl` | `felan-session/tests/generate` | `felan-session/parity`, `felan-session/lib` |
| `crates/felan-session/tests/fixtures/projection-edges.json` | `felan-session/tests/generate` | `felan-session/parity` |
| `crates/felan-session/tests/fixtures/repairs.json` | `felan-session/tests/generate` | `felan-session/parity` |
| `crates/felan-session/tests/fixtures/script.json` | `felan-session/tests/generate` | `felan-session/parity` |
| `crates/felan-session/tests/fixtures/session-directories.json` | `felan-session/tests/session-directories` | `felan-session/parity` |
| `crates/felan-session/tests/fixtures/session-ids.json` | `felan-session/tests/generate` | `felan-session/lib` |
| `crates/felan-session/tests/fixtures/v1-script.json` | `felan-session/tests/generate` | `felan-session/parity` |
| `crates/felan-session/tests/fixtures/v1.json` | `felan-session/tests/generate` | `felan-session/parity` |
| `crates/felan-session/tests/fixtures/v1.jsonl` | `felan-session/tests/generate` | `felan-session/parity` |
| `crates/felan-session/tests/fixtures/v2-script.json` | `felan-session/tests/generate` | `felan-session/parity` |
| `crates/felan-session/tests/fixtures/v2.json` | `felan-session/tests/generate` | `felan-session/parity` |
| `crates/felan-session/tests/fixtures/v2.jsonl` | `felan-session/tests/generate` | `felan-session/parity` |
| `crates/felan-store/src/schema/rows.json` | `felan-store/tests/export-schemas` | `felan-store/lib` |
| `crates/felan-store/tests/reference/remote.json` | `felan-store/tests/record-remote` | `felan-store/lib` |
| `crates/felan-tools/src/definitions.json` | `felan-tools/tests/generate` | `felan-tools/parity` |
| `crates/felan-tools/tests/oracle.json` | `felan-tools/tests/generate` | `felan-tools/parity` |
| `crates/felan-tools/tests/queue-missing.json` | `felan-tools/tests/generate` | `felan-tools/lib` |
| `crates/felan-tools/tests/queue.json` | `felan-tools/tests/generate` | `felan-tools/lib` |
| `crates/felan-tui-agents/cases/navigator.jsonl` | `felan-tui-agents/cases/record` | `felan-tui-agents/replay` |
| `crates/felan-tui-core/cases/colors.jsonl` | `felan-tui-core/cases/record-colors` | `felan-tui-core/colors` |
| `crates/felan-tui-core/cases/component.jsonl` | `felan-tui-core/cases/record-component` | `felan-tui-core/component` |
| `crates/felan-tui-core/cases/emoji.jsonl` | `felan-tui-core/cases/unicode` | `felan-tui-core/text` |
| `crates/felan-tui-core/cases/grapheme-ranges.jsonl` | `felan-tui-core/cases/record-text` | `felan-tui-core/text` |
| `crates/felan-tui-core/cases/images.jsonl` | `felan-tui-core/cases/record-images` | `felan-tui-core/images` |
| `crates/felan-tui-core/cases/layout.jsonl` | `felan-tui-core/cases/record-text` | `felan-tui-core/text` |
| `crates/felan-tui-core/cases/text.jsonl` | `felan-tui-core/cases/record-text` | `felan-tui-core/text` |
| `crates/felan-tui-core/cases/width-ranges.jsonl` | `felan-tui-core/cases/unicode` | `felan-tui-core/text` |
| `crates/felan-tui-core/src/unicode_data.rs` | `felan-tui-core/cases/unicode` | None |
| `crates/felan-tui-dialogs/cases/bindings.jsonl` | `felan-tui-dialogs/cases/record` | `felan-tui-dialogs/replay` |
| `crates/felan-tui-dialogs/cases/inputs.json` | `felan-tui-dialogs/cases/record` | `felan-tui-dialogs/replay` |
| `crates/felan-tui-dialogs/cases/recordings.jsonl` | `felan-tui-dialogs/cases/record` | `felan-tui-dialogs/replay` |
| `crates/felan-tui-editor/cases/completion.jsonl` | `felan-tui-editor/cases/record` | `felan-tui-editor/replay` |
| `crates/felan-tui-editor/cases/editor.jsonl` | `felan-tui-editor/cases/record` | `felan-tui-editor/replay` |
| `crates/felan-tui-editor/cases/wrap.jsonl` | `felan-tui-editor/cases/record` | `felan-tui-editor/replay` |
| `crates/felan-tui-forms/cases/decisions.jsonl` | `felan-tui-forms/cases/record` | `felan-tui-forms/parity` |
| `crates/felan-tui-forms/cases/forms.jsonl` | `felan-tui-forms/cases/record` | `felan-tui-forms/parity` |
| `crates/felan-tui-forms/cases/hyperlinks.jsonl` | `felan-tui-forms/cases/record-hyperlinks` | `felan-tui-forms/parity` |
| `crates/felan-tui-forms/cases/layout.json` | `felan-tui-forms/cases/record` | `felan-tui-forms/parity` |
| `crates/felan-tui-input/cases/bindings.jsonl` | `felan-tui-input/cases/record` | `felan-tui-input/replay` |
| `crates/felan-tui-input/cases/buffer.jsonl` | `felan-tui-input/cases/record` | `felan-tui-input/replay` |
| `crates/felan-tui-input/cases/editing.jsonl` | `felan-tui-input/cases/record` | `felan-tui-input/replay` |
| `crates/felan-tui-input/cases/helpers.jsonl` | `felan-tui-input/cases/record` | `felan-tui-input/replay` |
| `crates/felan-tui-input/cases/keys.jsonl` | `felan-tui-input/cases/record` | `felan-tui-input/replay` |
| `crates/felan-tui-markdown/cases/latex.jsonl` | `felan-tui-markdown/cases/record` | `felan-tui-markdown/reference` |
| `crates/felan-tui-markdown/cases/lifecycle.jsonl` | `felan-tui-markdown/cases/record` | `felan-tui-markdown/reference` |
| `crates/felan-tui-markdown/cases/markdown.jsonl` | `felan-tui-markdown/cases/record` | `felan-tui-markdown/reference` |
| `crates/felan-tui-markdown/src/latex/data.rs` | `felan-tui-markdown/cases/latex-data` | None |
| `crates/felan-tui-markdown/src/lexer/rules_data.rs` | `felan-tui-markdown/cases/generate-rules` | None |
| `crates/felan-tui-mermaid/cases/recorded.jsonl` | `felan-tui-mermaid/cases/record` | `felan-tui-mermaid/recorded` |
| `crates/felan-tui-panels/cases/hyperlinks.jsonl` | `felan-tui-panels/cases/record-hyperlinks` | `felan-tui-panels/parity` |
| `crates/felan-tui-panels/cases/panels.jsonl` | `felan-tui-panels/cases/record` | `felan-tui-panels/parity` |
| `crates/felan-tui-panels/tests/navigation/frames.jsonl` | `felan-tui-panels/tests/navigation/record` | `felan-tui-panels/parity` |
| `crates/felan-tui-screen/cases/alternate.jsonl` | `felan-tui-screen/cases/record` | `felan-tui-screen/alternate` |
| `crates/felan-tui-screen/cases/protocol.jsonl` | `felan-tui-screen/cases/record` | `felan-tui-screen/replay` |
| `crates/felan-tui-screen/cases/screen.jsonl` | `felan-tui-screen/cases/record` | `felan-tui-screen/replay` |
| `crates/felan-tui-screen/cases/search.jsonl` | `felan-tui-screen/cases/record` | `felan-tui-screen/lib` |
| `crates/felan-tui-screen/cases/wheel.jsonl` | `felan-tui-screen/cases/record` | `felan-tui-screen/alternate` |
| `crates/felan-tui-view/cases/activity-mode.jsonl` | `felan-tui-view/cases/record-activity` | `felan-tui-view/activity` |
| `crates/felan-tui-view/cases/activity-render.jsonl` | `felan-tui-view/cases/record-activity` | `felan-tui-view/activity` |
| `crates/felan-tui-view/cases/activity-state.jsonl` | `felan-tui-view/cases/record-activity` | `felan-tui-view/activity` |
| `crates/felan-tui-view/cases/hints.jsonl` | `felan-tui-view/cases/record-transcript` | None |
| `crates/felan-tui-view/cases/hyperlinks.jsonl` | `felan-tui-view/cases/record-hyperlinks` | `felan-tui-view/transcript` |
| `crates/felan-tui-view/cases/keybindings.json` | `felan-tui-view/cases/record-transcript` | `felan-tui-view/transcript`, `felan-tui-view/lib`, `felan-tui-forms/parity` |
| `crates/felan-tui-view/cases/presentation-cli-options.json` | `felan-tui-view/cases/record-transcript` | `felan-tui-view/lib` |
| `crates/felan-tui-view/cases/presenters.jsonl` | `felan-tui-view/cases/record-presenters` | `felan-tui-view/presenters` |
| `crates/felan-tui-view/cases/startup-header.json` | `felan-tui-view/cases/record-startup-header` | `felan-tui-view/lib` |
| `crates/felan-tui-view/cases/theme.jsonl` | `felan-tui-view/cases/record-theme` | `felan-tui-view/theme` |
| `crates/felan-tui-view/cases/transcript.jsonl` | `felan-tui-view/cases/record-transcript` | `felan-tui-view/transcript`, `felan-tui-forms/parity` |
| `crates/felan-tui-view/themes/dark.json` | `felan-tui-view/cases/record-theme` | `felan-tui-view/lib` |
| `crates/felan-tui-view/themes/felan-dark.json` | `felan-tui-view/cases/record-theme` | `felan-tui-view/lib` |
| `crates/felan-tui-view/themes/felan-light.json` | `felan-tui-view/cases/record-theme` | `felan-tui-view/lib` |
| `crates/felan-tui-view/themes/light.json` | `felan-tui-view/cases/record-theme` | `felan-tui-view/lib` |
| `crates/felan-tui-view/themes/system.json` | `felan-tui-view/cases/record-theme` | `felan-tui-view/lib` |
| `crates/felan-tui-widgets/cases/widgets.jsonl` | `felan-tui-widgets/cases/record` | `felan-tui-widgets/replay` |
| `crates/felan-tui/cases/application.json` | `felan-tui/cases/record` | `felan-tui/application` |
| `crates/felan-tui/cases/capabilities.jsonl` | `felan-tui/cases/record-capabilities` | `felan-tui/lib` |
| `crates/felan-tui/cases/mounts.json` | `felan-tui/cases/record-mounts` | `felan-tui/lib` |
| `crates/felan-tui/cases/thinking-models.json` | `felan-tui/cases/record-thinking-models` | None |
| `crates/felan-tui/tests/terminal-voice-cases.json` | `felan-tui/tests/terminal-voice-record` | `felan-tui/terminal_voice` |
| `crates/felan-tui/tests/voice-input-cases.json` | `felan-tui/tests/voice-input-record` | `felan-tui/voice_input`, `felan-tui/lib` |
| `crates/felan-tui/tests/voice-view-cases.json` | `felan-tui/tests/voice-view-record` | `felan-tui/voice_view` |
| `crates/felan-voice-engine/fixtures/delegation.json` | `felan-voice-engine/tests/record-delegation` | `felan-voice-engine/delegation` |
| `crates/felan-voice-engine/fixtures/engine.json` | `felan-voice-engine/tests/record-engine` | `felan-voice-engine/engine` |
| `crates/felan-voice-engine/fixtures/pure.json` | `felan-voice-engine/tests/pure-record` | `felan-voice-engine/pure` |
| `crates/felan-voice-media/tests/recording.json` | `felan-voice-media/tests/record` | `felan-voice-media/driver_replay`, `felan-voice-media/lib` |
| `crates/felan-voice-protocol/tests/cases.json` | `felan-voice-protocol/tests/record` | `felan-voice-protocol/codec` |
| `crates/felan-voice-protocol/tests/json-gaps.json` | `felan-voice-protocol/tests/record` | `felan-voice-protocol/codec` |
| `crates/felan-voice-runtime/tests/cases.json` | `felan-voice-runtime/tests/record` | `felan-voice-runtime/broker`, `felan-voice-runtime/control`, `felan-voice-runtime/replay`, `felan-voice-runtime/run`, `felan-voice-runtime/settings` |
| `crates/felan-voice-sessions/tests/session-cases.json` | `felan-voice-sessions/tests/record` | `felan-voice-sessions/lifecycle`, `felan-voice-sessions/replay` |
| `crates/felan-voice-sessions/tests/text-cases.json` | `felan-voice-sessions/tests/record` | `felan-voice-sessions/replay` |
| `crates/felan-voice-sessions/tests/tool-definitions.json` | `felan-voice-sessions/tests/record` | `felan-voice-sessions/replay` |

## Unrecorded data

These files have no standalone recorder entry. Some have an external writer or require input that the current runner cannot express.

| Data path | Rust replay targets | Reason |
| --- | --- | --- |
| `crates/felan-daemon-bin/src/host.json` | `felan-daemon-bin/lib`, `felan-daemon-bin/pf3i_memory_tasks` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-daemon/src/host_config/schema.json` | `felan-daemon/lib` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-daemon/src/provider/builtin_names.json` | `felan-daemon/lib` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-daemon/src/provider/extension_config.json` | `felan-daemon/lib` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-daemon/src/provider/host.json` | `felan-daemon/lib` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-daemon/src/provider/local_manifest.json` | `felan-daemon/lib` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-daemon/src/session_lifecycle/powershell.json` | `felan-daemon/lib` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-daemon/tests/fixtures/tool-titles.json` | `felan-daemon/lib` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-engine/src/preamble.txt` | `felan-engine/lib` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-engine/src/retry/non_overflow_patterns.txt` | `felan-engine/lib` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-engine/src/retry/non_retryable_provider_limit_error_pattern.txt` | `felan-engine/lib` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-engine/src/retry/overflow_patterns.txt` | `felan-engine/lib` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-engine/src/retry/retryable_provider_error_pattern.txt` | `felan-engine/lib` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-claude-code/src/agent-sdk-package-lock.json` | None | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-claude-code/src/catalog.json` | `felan-ext-claude-code/lib` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-claude-code/src/config.json` | `felan-ext-claude-code/lib` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-claude-code/tests/activation.json` | None | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-claude-code/tests/auth.json` | None | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-claude-code/tests/helper-cases.json` | None | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-claude-code/tests/inspect.json` | None | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-claude-code/tests/live.json` | None | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-claude-code/tests/logging.json` | None | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-claude-code/tests/managed.json` | None | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-claude-code/tests/packaged-cli-activated.json` | None | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-claude-code/tests/packaged-cli-unactivated.json` | None | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-claude-code/tests/probe.json` | None | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-claude-code/tests/queue.json` | None | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-claude-code/tests/races.json` | None | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-claude-code/tests/recovery.json` | None | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-claude-code/tests/sdk-entry.json` | None | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-claude-code/tests/streams.json` | None | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-claude-code/tests/transcript.json` | None | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-memory/src/local/dreamer/classified-prompt.txt` | `felan-ext-memory/lib` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-memory/src/local/dreamer/prompt.txt` | `felan-ext-memory/lib` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-powerline/tests/publication.json` | `felan-ext-powerline/parity` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-web-access/tests/extract/cases.json` | `felan-ext-web-access/lib` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-web-access/tests/network/cases.json` | `felan-ext-web-access/lib` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-models-pi-messages/tests/system-patch.jsonl` | `felan-models-pi-messages/matrix` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-models-responses/tests/dns-errors.json` | `felan-models-responses/dns_errors` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-models/tests/dns-errors.json` | `felan-models/dns_errors` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-protocol/tests/exceptional-frames.json` | `felan-protocol/framing` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-protocol/tests/schema-cases.json` | `felan-protocol/schema` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-runtime/tests/signal-fallback.json` | `felan-runtime/lib` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-tui-core/cases/colors.differences.jsonl` | `felan-tui-core/colors` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-tui-core/cases/images.differences.jsonl` | `felan-tui-core/images` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-tui-core/cases/text.differences.jsonl` | `felan-tui-core/text` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-tui-editor/cases/fixture.json` | `felan-tui-editor/replay` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-tui-screen/src/terminal/write-log.original.hex` | `felan-tui-screen/lib` | Recorded by migration/tools/tui-compare/scenarios/logs/record-terminal.mjs outside the crate-script inventory. |
| `crates/felan-voice-sessions/src/tools.json` | `felan-voice-sessions/lib` | No recorder identified. This may be a hand-authored input or a difference description. |

## Outputs without a Rust replay

These outputs are migration inputs, migration references or generated product sources rather than Rust expected-output fixtures.

| Data path | Writer | Reason |
| --- | --- | --- |
| `crates/felan-daemon/src/session_files/html/dark.css` | `felan-daemon/tests/export-template` | Stylesheet embedded in the HTML exporter. No Rust fixture test directly replays its recorded bytes. |
| `crates/felan-daemon/src/session_files/html/light.css` | `felan-daemon/tests/export-template` | Stylesheet embedded in the HTML exporter. No Rust fixture test directly replays its recorded bytes. |
| `crates/felan-daemon/src/session_files/html/system.css` | `felan-daemon/tests/export-template` | Stylesheet embedded in the HTML exporter. No Rust fixture test directly replays its recorded bytes. |
| `crates/felan-daemon/tests/export-usage.json` | `felan-daemon/tests/export-template` | No Rust replay found. |
| `crates/felan-daemon/tests/voice/config.json` | `felan-daemon/tests/voice/record-config` | No Rust replay found. |
| `crates/felan-ext-claude-code/tests/cli-auth.json` | `felan-ext-claude-code/tests/auth` | No Rust replay found. |
| `crates/felan-ext-claude-code/tests/cli-helper-cases.json` | `felan-ext-claude-code/tests/helper-cases` | No Rust replay found. |
| `crates/felan-ext-claude-code/tests/cli-k7b-capture.json` | `felan-ext-claude-code/tests/k7b-record` | No Rust replay found. |
| `crates/felan-ext-claude-code/tests/cli-live.json` | `felan-ext-claude-code/tests/live` | No Rust replay found. |
| `crates/felan-ext-claude-code/tests/cli-queue.json` | `felan-ext-claude-code/tests/queue` | No Rust replay found. |
| `crates/felan-ext-claude-code/tests/cli-races.json` | `felan-ext-claude-code/tests/races` | No Rust replay found. |
| `crates/felan-ext-claude-code/tests/cli-recovery.json` | `felan-ext-claude-code/tests/recovery` | No Rust replay found. |
| `crates/felan-ext-claude-code/tests/cli-streams.json` | `felan-ext-claude-code/tests/streams` | No Rust replay found. |
| `crates/felan-ext-claude-code/tests/history-import.json` | `felan-ext-claude-code/tests/history` | No Rust replay found. |
| `crates/felan-tui-view/cases/hints.jsonl` | `felan-tui-view/cases/record-transcript` | No Rust replay found. |
| `crates/felan-tui/cases/thinking-models.json` | `felan-tui/cases/record-thinking-models` | No Rust replay found. |

## Support scripts

Every script appears exactly once in `manifest.json`, either as a recorder or as a support script. Non-writing comparisons remain checks and are not replaced by replaying the recorded files.

| Script | Reason |
| --- | --- |
| `crates/felan-auth/tests/device.mjs` | OAuth case definitions imported by the auth recorder. |
| `crates/felan-auth/tests/keys.mjs` | API-key cases imported by the auth recorder. |
| `crates/felan-auth/tests/lock.mjs` | Interactive live lock comparison used by the Rust lock test. |
| `crates/felan-auth/tests/openai.mjs` | OAuth case definitions imported by the auth recorder. |
| `crates/felan-auth/tests/other.mjs` | OAuth case definitions imported by the auth recorder. |
| `crates/felan-auth/tests/regenerate.sh` | Node availability wrapper for the auth recorder. |
| `crates/felan-catalog/scripts/reference.mjs` | Shared original-package paths and isolated reference environment. |
| `crates/felan-catalog/tests/builtin.mjs` | Live built-in model oracle consumed by the Rust builtin test. |
| `crates/felan-catalog/tests/host.mjs` | Live host parity oracle consumed by the Rust host test. |
| `crates/felan-catalog/tests/registry.mjs` | Live registry oracle consumed by the Rust registry test. |
| `crates/felan-catalog/tests/resolver.mjs` | Live model-resolution oracle consumed by the Rust resolver test. |
| `crates/felan-catalog/tests/restored.mjs` | Live restored-catalog oracle consumed by the Rust builtin test. |
| `crates/felan-catalog/tests/selection.mjs` | Live selection oracle consumed by the Rust selection test. |
| `crates/felan-catalog/tests/targeted.mjs` | Live targeted model oracle consumed by the Rust builtin test. |
| `crates/felan-client/tests/ts-daemon.mjs` | Isolated TypeScript daemon launcher used by the socket migration tests. It does not write checked-in recordings. |
| `crates/felan-daemon/cases/record-session-directory.mjs` | Records and compares migration/session-cases/scenarios/session-directory/reference.json outside crates. It writes no crate recording and has no Rust fixture replay. |
| `crates/felan-daemon/tests/client.mjs` | Live TypeScript client oracle used against a Rust test fixture. It does not record checked-in data. |
| `crates/felan-daemon/tests/lifecycle/config_oracle.mjs` | Live configuration oracle used by Rust lifecycle tests. |
| `crates/felan-daemon/tests/lifecycle/launcher.mjs` | Process-launch helper used by Rust lifecycle tests. |
| `crates/felan-daemon/tests/lifecycle/loader_oracle.mjs` | Live provider-loader oracle used by Rust lifecycle tests. |
| `crates/felan-daemon/tests/lifecycle/session_oracle.mjs` | Live session-provider oracle used by Rust lifecycle tests. |
| `crates/felan-daemon/tests/projection/pure-cases.mjs` | Helper imported by the projection oracle. |
| `crates/felan-daemon/tests/projection/record.mjs` | Live comparison writes a temporary output supplied by the Rust projection test. It has no checked-in output. |
| `crates/felan-daemon/tests/session_history/record.mjs` | Live comparison writes history and content-addressed inputs to a temporary directory supplied by the Rust test. It has no checked-in output. |
| `crates/felan-engine/tests/nested.mjs` | Non-writing live original oracle invoked by the nested Rust integration test. |
| `crates/felan-engine/tests/session-cases.mjs` | Non-writing check of recorded session comparison references. The engine README instructs users to run it after recording the named cases. |
| `crates/felan-ext-antigravity/cases/agy-group.mjs` | Fake process-group child. |
| `crates/felan-ext-antigravity/cases/agy-mcp.mjs` | Fake MCP CLI. |
| `crates/felan-ext-antigravity/cases/agy.sh` | Fake agy executable. |
| `crates/felan-ext-antigravity/helper/mcp-shim.mjs` | Runtime MCP socket shim. |
| `crates/felan-ext-antigravity/helper/tool-hook.mjs` | Runtime tool hook. |
| `crates/felan-ext-ask-user/tests/cases.mjs` | Scenario definitions and collection helper. |
| `crates/felan-ext-background-bash/src/scripts/launch.sh` | Runtime job launcher. |
| `crates/felan-ext-background-bash/src/scripts/publish-job-file.sh` | Runtime job-file publisher. |
| `crates/felan-ext-background-bash/src/scripts/remove-job.py` | Runtime job cleanup helper. |
| `crates/felan-ext-background-bash/src/scripts/runner.sh` | Runtime job runner. |
| `crates/felan-ext-background-bash/src/scripts/wait.sh` | Runtime job wait helper. |
| `crates/felan-ext-browser/tests/cases.mjs` | Scenario definitions and collection helper. |
| `crates/felan-ext-browser/tests/helpers.mjs` | Helper cases used by the generator. |
| `crates/felan-ext-browser/tests/policies.mjs` | Policy cases used by the generator. |
| `crates/felan-ext-browser/tests/support/agent-browser.sh` | Fake browser executable for Rust tests. |
| `crates/felan-ext-claude-code/tests/fake-claude.mjs` | Fake CLI used by recorders and Rust tests. |
| `crates/felan-ext-claude-code/tests/history-import.mjs` | Exports the import recorder called by history.mjs. Direct execution only runs the stdin oracle with --replay-import. Rust lib tests use that oracle to replay history-import.json. |
| `crates/felan-ext-claude-code/tests/legacy-cli-fixture.mjs` | Shared recording and isolated fake-CLI helper. |
| `crates/felan-ext-claude-code/tests/legacy-cli-program.mjs` | Fake CLI program used by legacy fixture cases. |
| `crates/felan-ext-claude-code/tests/live-cli.mjs` | Fake CLI behavior for live cases. |
| `crates/felan-ext-claude-code/tests/race-cli.mjs` | Fake CLI behavior for race cases. |
| `crates/felan-ext-claude-code/tests/record-all.mjs` | Wrapper runs the local recorders and repeats logging in comparison mode after writing. |
| `crates/felan-ext-claude-code/tests/records.mjs` | History record helper. |
| `crates/felan-ext-claude-code/tests/recovery-cli.mjs` | Fake CLI behavior for recovery cases. |
| `crates/felan-ext-claude-code/tests/route-cases.mjs` | Routing case definitions. |
| `crates/felan-ext-claude-code/tests/stream-cases.mjs` | Stream case definitions. |
| `crates/felan-ext-claude-code/tests/tool-cli.mjs` | Fake CLI tool behavior. |
| `crates/felan-ext-claude-code/tests/transcript-rebuild/record.mjs` | Writes temporary output for the wrapper to compare or copy. |
| `crates/felan-ext-codemode/record.mjs` | Recorder implementation invoked inside the isolated shell wrapper. |
| `crates/felan-ext-codemode/src/catalog.js` | Generated runtime source consumed by Rust. |
| `crates/felan-ext-codemode/src/prelude.js` | Generated runtime source consumed by Rust. |
| `crates/felan-ext-codex/tests/cases.mjs` | Case collection helper. |
| `crates/felan-ext-codex/tests/images.mjs` | Image and authentication case collection helper. |
| `crates/felan-ext-codex/tests/patch.mjs` | Exports patch cases to generate.mjs. It does not record independently. |
| `crates/felan-ext-codex/tests/requests.mjs` | Request case collection helper. |
| `crates/felan-ext-context-view/tests/cases.mjs` | Scenario definitions. |
| `crates/felan-ext-context-view/tests/ui-cases.mjs` | UI case collection helper. |
| `crates/felan-ext-context/tests/cases.mjs` | Scenario definitions. |
| `crates/felan-ext-felan-api/tests/cases.mjs` | Scenario definitions. |
| `crates/felan-ext-fusion/tests/cases.mjs` | Scenario collection helper. |
| `crates/felan-ext-insights/assets/report.js` | Embedded dashboard asset generated by insights/tests/generate.mjs. |
| `crates/felan-ext-markitdown/tests/cases.mjs` | Case helper imported by tests/generate.mjs. |
| `crates/felan-ext-memory/tests/process-recovery.mjs` | Direct process-recovery comparison invoked by the Rust process_recovery integration test. |
| `crates/felan-ext-memory/tests/storage-peer.mjs` | Node peer used by cross-process storage comparisons. |
| `crates/felan-ext-model-tools/tests/cases.mjs` | Case helper imported by the generator. |
| `crates/felan-ext-powerline/tests/cases.mjs` | Case helper imported by the generator. |
| `crates/felan-ext-powerline/tests/controller.mjs` | Controller case helper imported by cases.mjs. |
| `crates/felan-ext-prewalk/tests/cases.mjs` | Case and recording helper imported by the generator. |
| `crates/felan-ext-prompt-history/tests/matrix.mjs` | Fixture matrix imported by the generator. |
| `crates/felan-ext-rtk-optimizer/tests/cases.mjs` | Case helper imported by the generator. |
| `crates/felan-ext-session-compaction/tests/cases.mjs` | Recall case helper imported by the generator. |
| `crates/felan-ext-session-compaction/tests/expiry_oracle.mjs` | Expiry case helper imported by cache_oracle.mjs. |
| `crates/felan-ext-session-compaction/tests/hook-cases.mjs` | Hook case helper imported by hook-generate.mjs. |
| `crates/felan-ext-session-compaction/tests/prune_oracle.mjs` | Prune case helper imported by cache_oracle.mjs. |
| `crates/felan-ext-session-compaction/tests/summary-cases.mjs` | Summary case helper imported by the generator. |
| `crates/felan-ext-session-title/tests/cases.mjs` | Case helper imported by the generator. |
| `crates/felan-ext-subagents/tests/cases.mjs` | Case helper imported by the generator. |
| `crates/felan-ext-web-access/tests/cases.mjs` | Tool case helper imported by tools.mjs. |
| `crates/felan-ext-web-access/tests/providers/loader.mjs` | Module loader registered by providers/generate.mjs. |
| `crates/felan-extension/tests/bindings.mjs` | Probe helper imported by the generator. |
| `crates/felan-extension/tests/channels.mjs` | Direct comparison invoked by the channels integration test. |
| `crates/felan-extension/tests/namespaces.mjs` | Probe helper imported by the generator. |
| `crates/felan-models-anthropic/tests/regenerate.sh` | Isolated wrapper for the matrix generator. |
| `crates/felan-models-classifiers/tests/regenerate.sh` | Isolated wrapper for the classifier recorder, including its --llama and --stdout modes. |
| `crates/felan-models-llama/cases/inputs.mjs` | Case definitions imported by the llama recorder. |
| `crates/felan-models-mistral/tests/regenerate.sh` | Environment wrapper for the Mistral recorder. |
| `crates/felan-models-pi-messages/tests/regenerate.sh` | Isolated wrapper for the Pi messages recorder. |
| `crates/felan-runtime/tests/linux-pty.mjs` | Linux-only live PTY oracle used by tests/linux_pty.rs. Its output is compared during the test, not saved in checked-in data. |
| `crates/felan-runtime/tests/reference.mjs` | Live host-runtime oracle used by tests/parity.rs. Recording signal-fallback.json requires a JSON scenario on stdin and an isolated fixture directory, not command-line record arguments. |
| `crates/felan-store/tests/boundaries.mjs` | Live transaction-boundary comparison in the store unit tests. |
| `crates/felan-store/tests/crash.mjs` | Live crash-recovery comparison in the store unit tests. |
| `crates/felan-store/tests/create-store.mjs` | Creates an isolated store for live Rust and original comparisons. |
| `crates/felan-store/tests/damage.mjs` | Live damaged-store comparison in the store unit tests. |
| `crates/felan-store/tests/fixture.mjs` | Shared isolated store and fixture helper. |
| `crates/felan-store/tests/guards.mjs` | Live ownership-guard comparison in the store unit tests. |
| `crates/felan-store/tests/held.mjs` | Live held-run comparison in the store unit tests. |
| `crates/felan-store/tests/large.mjs` | Live large-input comparison in the store unit tests. |
| `crates/felan-store/tests/maintenance.mjs` | Live maintenance comparison in the store unit tests. |
| `crates/felan-store/tests/mutations.mjs` | Live mutation comparison in the store unit tests. |
| `crates/felan-store/tests/protocol.mjs` | Interactive original protocol parser used by store comparisons. |
| `crates/felan-store/tests/read-store.mjs` | Reads and compares an isolated store during live tests. |
| `crates/felan-store/tests/retention.mjs` | Live retention comparison in the store unit tests. |
| `crates/felan-tui-core/cases/reference.mjs` | Shared Pi imports, case paths and version checks. |
| `crates/felan-tui-dialogs/cases/scenarios.mjs` | Scenario and reference-input builder imported by the dialog recorder. |
| `crates/felan-tui-editor/cases/fd.mjs` | Temporary stand-in fd executable copied and invoked by the editor recorder. |
| `crates/felan-tui-markdown/cases/record.mjs` | Recorder implementation invoked under the permissions and sandbox established by record.sh. Direct invocation without those permissions fails. |
| `crates/felan-tui-mermaid/cases/inputs.mjs` | Input corpus imported by the Mermaid recorder. |
| `crates/felan-tui-screen/cases/record-alternate.mjs` | Writes alternate-screen cases through the parent recorder's callback. |
| `crates/felan-tui-view/cases/hyperlinks-support.mjs` | Shared hyperlink fixtures and output helper. |
| `crates/felan-tui/cases/terminal-scenarios.mjs` | Exports tmux scenarios using application.json and thinking-models.json. It reads those files and never records them. |

## Recording prerequisites and corpus builders

- Use Node.js 22.23.4 and the built checkout under `original/`. A successful skip is not a recording. The runner must reject skipped generators.
- `invocations` lists separate recording modes for one script. It does not create multiple script entries. `replace` removes declared outputs only inside the scratch checkout for exclusive-create writers.
- The daemon and remote-store oracle entries use the runner's `{runtime}` placeholder and `fixturePrefix` setup. The runtime signal-fallback oracle still requires a JSON scenario on stdin. The standalone system-patch fixture also needs case selection that its generator does not provide.
- The Unicode generator needs Unicode 17.0 `emoji-test.txt` at `/tmp/emoji-test-17.txt`. It does not download the file.
- The Markdown and codemode wrappers use macOS `sandbox-exec`. The wrappers establish isolation and must not be bypassed. The Markdown wrapper also uses Node filesystem permissions.
- The theme recorder copies `dark.json`, `light.json`, `felan-dark.json` and `felan-light.json`, and writes `system.json`. Copy the checkout structure into scratch, not just individual scripts.
- `felan-tui-view/cases/record-activity.mjs`, `record-presenters.mjs` and `felan-tui-markdown/cases/record.mjs` build corpora from session references or documentation. Commit `3d9af5e1` deferred these three builders because their inputs changed. Commit `e1e19f0c` later recorded them against `4706dedd`. These are historical commit results, not checks run for this inventory.
- The coding-tool recorder requires `rg` on `PATH`. The Unicode input and macOS sandbox requirements are not installed by the runner.
- The navigator, panels and transcript recorders also read session references. Presenter recording follows transcript recording because it reads the generated `hints.jsonl`. The remote gap recording follows the exchange recording.
- The web-access `tools.mjs --replay` check requires a built Rust `tool_cases` integration-test executable. The memory process-recovery comparison also invokes its Rust integration-test executable. Neither comparison is replaced by recording data.
- The shutdown, client, session, remote, navigator, panels, view and widget READMEs describe run-dependent fields. The manifest now declares the remaining run-value rules. The maintained table is in README.md.

## Audit scope

This source audit preceded execution and describes the inventory at that point. README.md has the maintained generated tables. REPORT.md records the executed checks and unresolved differences.
