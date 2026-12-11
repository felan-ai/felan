# Fast sweep build patches

At the root of a fresh `git archive 79ed55bd` copy, run `git apply /absolute/path/to/variant.patch`; check it first with `git apply --check`.

Build `felan-daemon-bin` in release mode. Apply only one patch per copy. The combination patches include both changes and do not depend on other patches. The baseline uses no patch, and both jemalloc runs use `jemalloc.patch`. Pass `--jemalloc-decay-ms 0` to the memory runner for the zero-decay run.

The trim patches call glibc's `malloc_trim` and have no trim effect on macOS. Their unsafe call is for the experiment. Shipping it would require approval and an exception to the Rust workspace's rules. The allocator patches change the comparison executable only, not the unified `felan` executable. See the [run instructions](../../tools/perf-compare/memory/README.md).
