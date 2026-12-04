import base64
import errno
import fcntl
import json
import os
import pty
import selectors
import signal
import struct
import sys
import termios
import time
import tty


def emit(*fields):
    print(json.dumps(fields, separators=(',', ':')), flush=True)


def interrupted(signum, frame):
    raise SystemExit(128 + signum)


stdin = os.fdopen(0, "rb", buffering=0)
config = json.loads(stdin.readline())
argv, env, cwd, width, height = (config[key] for key in ('argv', 'env', 'cwd', 'width', 'height'))
started = time.monotonic_ns()
pid, fd = pty.fork()
if pid == 0:
    tty.setraw(0)
    fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack('HHHH', height, width, 0, 0))
    os.chdir(cwd)
    os.execve(argv[0], argv, env)

signal.signal(signal.SIGTERM, interrupted)
signal.signal(signal.SIGINT, interrupted)
emit('start', pid, started)
try:
    with selectors.DefaultSelector() as selector:
        selector.register(fd, selectors.EVENT_READ)
        selector.register(stdin, selectors.EVENT_READ)
        while True:
            for key, _ in selector.select():
                if key.fd == fd:
                    try:
                        data = os.read(fd, 65536)
                    except OSError as error:
                        if error.errno != errno.EIO:
                            raise
                        data = b''
                    if not data:
                        raise SystemExit(0)
                    emit('data', time.monotonic_ns(), base64.b64encode(data).decode('ascii'))
                else:
                    command = stdin.readline()
                    if not command:
                        raise SystemExit(0)
                    index, encoded = json.loads(command)
                    if encoded is None:
                        raise SystemExit(0)
                    data = base64.b64decode(encoded)
                    when = time.monotonic_ns()
                    while data:
                        data = data[os.write(fd, data):]
                    emit('sent', index, when)
finally:
    try:
        os.kill(pid, signal.SIGTERM)
    except ProcessLookupError:
        pass
    deadline = time.monotonic() + 1
    while True:
        reaped, status, usage = os.wait4(pid, os.WNOHANG)
        if reaped:
            break
        if time.monotonic() >= deadline:
            os.kill(pid, signal.SIGKILL)
            _, status, usage = os.wait4(pid, 0)
            break
        time.sleep(0.01)
    os.close(fd)
    emit('exit', status, usage.ru_maxrss)
