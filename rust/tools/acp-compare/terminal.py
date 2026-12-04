import errno
import os
import pty
import selectors
import signal
import sys
import termios


def run(command):
    diagnostics = os.dup(2)
    child, master = pty.fork()
    if child == 0:
        os.dup2(diagnostics, 2)
        os.close(diagnostics)
        mode = termios.tcgetattr(0)
        mode[3] &= ~(termios.ECHO | termios.ECHONL)
        termios.tcsetattr(0, termios.TCSANOW, mode)
        os.execv(command[0], command)
    os.close(diagnostics)

    def stop(_signum, _frame):
        try:
            os.kill(child, signal.SIGTERM)
        except ProcessLookupError:
            pass

    signal.signal(signal.SIGTERM, stop)
    signal.signal(signal.SIGINT, stop)
    with selectors.DefaultSelector() as selector:
        selector.register(0, selectors.EVENT_READ)
        selector.register(master, selectors.EVENT_READ)
        while selector.get_map():
            for key, _ in selector.select():
                try:
                    chunk = os.read(key.fd, 8192)
                except OSError as error:
                    if key.fd != master or error.errno != errno.EIO:
                        raise
                    chunk = b""
                if key.fd == 0:
                    if chunk:
                        os.write(master, chunk)
                    else:
                        selector.unregister(0)
                        stop(None, None)
                elif chunk:
                    os.write(1, chunk)
                else:
                    _, status = os.waitpid(child, 0)
                    code = os.waitstatus_to_exitcode(status)
                    return code if code >= 0 else 128 - code


sys.exit(run(sys.argv[1:]))
