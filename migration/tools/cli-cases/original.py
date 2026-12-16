import json
import os
import pwd
import shutil
import sys
from pathlib import Path


here = Path(__file__).resolve().parent
repo = here.parents[2]
args = sys.argv[1:]
inputs = (here / 'inputs.jsonl').read_text(encoding='utf-8').splitlines()
marker = '@runtime@'
if (not args or args[0] in ('daemon', 'update')
        or args not in [json.loads(line)['args'] for line in inputs]
        or args.count(marker) != 1 or args.index(marker) == 0
        or args[args.index(marker) - 1] != '--daemon-runtime'):
    sys.exit('Refusing unreviewed CLI arguments or missing isolated runtime.')
node = shutil.which('node')
original = repo / 'original'
if not node or not (original / 'apps/felan/dist/cli.js').is_file():
    sys.exit('Record and replay require Node and the built TypeScript CLI.')

launch = '''set -eu
node=$1; cli=$2; shift 2
args=()
for arg do
    if [[ $arg == @runtime@ ]]; then arg=$XDG_RUNTIME_DIR; fi
    args+=("$arg")
done
exec "$node" "$cli" "${args[@]}"
'''
os.chdir(original)
real_state = Path(pwd.getpwuid(os.getuid()).pw_dir) / '.felan'
sandbox = '/usr/bin/sandbox-exec'
os.execve(sandbox, [sandbox, '-D', f'REAL_STATE={real_state}', '-f', str(here / 'offline.sb'),
                    '/bin/bash', 'scripts/test-isolated.sh', '/bin/bash', '-c', launch,
                    'run-case', node, 'apps/felan/dist/cli.js', *args],
          {'PATH': '/usr/bin:/bin', 'HOME': '/var/empty', 'LANG': 'en_US.UTF-8'})
