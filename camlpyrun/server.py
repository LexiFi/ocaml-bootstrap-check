"""Running a program many times without paying for its initialisation
each time (Unix only).

Running the compiler means loading and initialising its ~140 units (a few
seconds) before compiling anything, and a build runs it hundreds of times.
Instead:

    python3 -m camlpyrun --serve SOCKET [OPTIONS] FILE.ml...

parses the program and runs all its units but the last one (e.g.
driver/main.ml for ocamlc, whose initialisation runs the compiler), then
waits for clients on the Unix socket SOCKET. For each client,

    python3 -m camlpyrun.client SOCKET [ARG...]

it forks: the child process, in exactly the state of a fresh process after
the initialisation, runs the last unit and std_exit.ml with the client's
arguments, working directory, environment, standard input, output and
error (passed over the socket), and sends back its exit status. Children
run in parallel (e.g. with make -j).

The environment and working directory the program sees during its
initialisation are the server's.

If the client's environment sets CAMLPYRUN_PROFILE=FILE, the child runs
under cProfile and writes its statistics to FILE.
"""

import json
import os
import socket
import struct
import sys
import warnings

from .runtime import sys as runtime_sys
from .driver import prepare, program_name


def serve(path, paths, stdlib):
    """Prepare the program made of the .ml files `paths`, then serve
    clients on the Unix socket `path` (forever)."""
    from .__main__ import execute
    program, sources = prepare(paths, stdlib)
    *init, main, std_exit = sources

    def initialise():
        runtime_sys.set_argv([program_name(paths)])
        for p, text in init:
            program.load(p, text)
    status = execute(initialise)
    if status != 0:
        return status
    # Parse the rest once here, not in each child.
    for p, text in (main, std_exit):
        program.parse(p, text)

    if os.path.exists(path):
        os.remove(path)
    listener = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    listener.bind(path)
    listener.listen(64)
    # Forking from this thread (see __main__.with_big_stack) is safe here:
    # the main thread only waits for it.
    warnings.filterwarnings("ignore", category=DeprecationWarning,
                            message=".*fork.*")
    print("camlpyrun: serving %s on %s" % (paths[-1], path),
          file=sys.stderr, flush=True)
    while True:
        conn, _ = listener.accept()
        reap()
        if os.fork() == 0:
            listener.close()
            os._exit(handle(conn, program, paths, main, std_exit, execute))
        conn.close()


def reap():
    """Wait for the children that have finished (not with SIGCHLD ignored:
    children would inherit that, and then could not wait for their own
    children, e.g. in Sys.command)."""
    try:
        while os.waitpid(-1, os.WNOHANG)[0] != 0:
            pass
    except ChildProcessError:
        pass


def handle(conn, program, paths, main, std_exit, execute):
    """In a child process: run the request of a client; return the exit
    status."""
    try:
        request, fds = receive(conn)
        if request is None:     # a client checking that we are up
            return 0
        for fd, target in zip(fds, (0, 1, 2)):
            os.dup2(fd, target)
            os.close(fd)
        os.chdir(request["cwd"])
        os.environ.clear()
        os.environ.update(request["env"])
        runtime_sys.set_argv([request.get("argv0") or program_name(paths)]
                         + request["args"])

        def run():
            for p, text in (main, std_exit):
                program.load(p, text)
        profile = os.environ.get("CAMLPYRUN_PROFILE")
        if profile:
            # Profile the child (cProfile format, see pstats)
            import cProfile
            profiler = cProfile.Profile()
            status = profiler.runcall(execute, run)
            profiler.dump_stats(profile)
        else:
            status = execute(run)
    except Exception as e:
        print("camlpyrun server: %s" % e, file=sys.stderr)
        status = 3
    try:
        conn.sendall(struct.pack(">i", status))
    except OSError:
        pass
    return status


def receive(conn):
    """A request: a length-prefixed JSON message and three file
    descriptors (None if the client closed the connection at once)."""
    data, fds, _, _ = socket.recv_fds(conn, 1 << 20, 3)
    if not data:
        return None, fds
    (length,) = struct.unpack(">I", data[:4])
    while len(data) < 4 + length:
        chunk = conn.recv(1 << 20)
        if not chunk:
            raise RuntimeError("truncated request")
        data += chunk
    return json.loads(data[4:4 + length]), fds
