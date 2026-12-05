import os
import pwd
import socket
import subprocess
import sys
import tempfile
from pathlib import Path


probe = '''import errno, socket, sys
endpoints = [(socket.AF_UNIX, sys.argv[1]), (socket.AF_INET, ('127.0.0.1', int(sys.argv[2])))]
for family, address in endpoints:
    with socket.socket(family) as client:
        status = client.connect_ex(address)
    if status not in (errno.EPERM, errno.EACCES):
        sys.exit(f'{family.name}: expected a sandbox denial, got {status}')
    print(f'{family.name}: {errno.errorcode[status]}')
'''
profile = Path(__file__).resolve().with_name('offline.sb')
state = Path(pwd.getpwuid(os.getuid()).pw_dir) / '.felan'
with tempfile.TemporaryDirectory(dir='/tmp') as root, socket.socket(socket.AF_UNIX) as unix, socket.socket() as tcp:
    unix.bind(f'{root}/probe.sock')
    unix.listen()
    tcp.bind(('127.0.0.1', 0))
    tcp.listen()
    result = subprocess.run(['/usr/bin/sandbox-exec', '-D', f'REAL_STATE={state}', '-f', str(profile),
                             sys.executable, '-I', '-B', '-c', probe, unix.getsockname(), str(tcp.getsockname()[1])],
                            capture_output=True, text=True)
    sys.stdout.write(result.stdout)
    sys.stderr.write(result.stderr)
    sys.exit(result.returncode)
