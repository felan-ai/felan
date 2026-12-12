# RTK Optimizer Extension

- Route RTK discovery, rewriting, configuration, and all other host I/O through `AgentRuntime`.
- The host installs RTK under its dependency policy. The extension never runs the installer itself; only `/rtk install` asks the host to. Pin both the reviewed official installer and RTK release, and verify the installer digest before execution. While the host reports an install in progress, do not warn that RTK is missing.
- Support ordinary `bash` (`command`) and Codex `exec_command` (`cmd`) symmetrically. Preserve Codex result envelopes and associate `write_stdin` sessions with their originating command.
- Keep lossy `read` compaction opt-in. Explicit ranges and short reads must remain exact.
- Keep configuration in the declarative extension settings; invalid configuration must be rejected before activation and reported through the extension host when one is available.
- Preserve the upstream pi-rtk-optimizer attribution in LICENSE, NOTICE, and the repository root NOTICE.
