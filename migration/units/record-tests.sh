#!/usr/bin/env bash
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
# The TypeScript original, at the commit in migration/ORIGINAL.
original=$root/original
scratch=$(mktemp -d /tmp/felan-unit-tests.XXXXXX)
trap 'rm -rf "$scratch"' EXIT
mkdir -p "$scratch/node_modules" "$scratch/migration/units"
cp "$original/package.json" "$scratch/"
ln -s "$original/node_modules/vitest" "$scratch/node_modules/vitest"
cat > "$scratch/config.mjs" <<'JS'
import { fileURLToPath } from 'node:url';
const file = path => fileURLToPath(new URL(path, import.meta.url));
export default {cacheDir: file('./cache'), resolve: {alias: [
  {find: '../src/index.js', replacement: file('./packages/agent-core/src/model-tiers.ts')},
  {find: '../src/cli-main.js', replacement: file('./no-launch.mjs')},
  {find: '../src/daemon-command.js', replacement: file('./no-launch.mjs')},
]}};
JS
cat > "$scratch/no-launch.mjs" <<'JS'
export function runCli() { throw new Error('Client execution disabled during pure-unit recording'); }
export const runDaemonCommand = runCli;
JS
for name in model-tiers data cli-command-suggestions; do
  filter=()
  case "$name" in
    model-tiers) pkg=packages/agent-core; spec=model-tiers;;
    data) pkg=packages/ext-tasks; spec=view;;
    cli-command-suggestions) pkg=apps/felan; spec=$name
      filter=(-t 'suggests daemon for|recognizes a bare|recognizes savings|does not guess between');;
  esac
  unit="$root/migration/units/$name"
  copy="$scratch/migration/units/$name"
  test_file="$pkg/test/$spec.test.ts"
  mkdir -p "$scratch/$pkg/test" "$copy"
  cp -R "$original/$pkg/src" "$original/$pkg/package.json" "$scratch/$pkg/"
  cp "$original/$test_file" "$scratch/$test_file"
  ln -s "$original/$pkg/node_modules" "$scratch/$pkg/node_modules"
  cp "$unit/rust-anything.json" "$copy/"
  /usr/bin/time -p "$original/scripts/test-isolated.sh" env "CARGO_TARGET_DIR=${CARGO_TARGET_DIR:?}" \
    rust-anything record "$copy" --inputs "$unit/inputs.jsonl" --from-tests -- \
    "$original/node_modules/.bin/vitest" run --root "$scratch" --config "$scratch/config.mjs" \
    --maxWorkers=2 "$test_file" "${filter[@]}"
  diff -qr "$original/$pkg/src" "$scratch/$pkg/src"
  cp "$copy/cases.jsonl" "$copy/recorded-from.json" "$unit/"
done
