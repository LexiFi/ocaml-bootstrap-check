"""Client of a camlpyrun server (see server.py):

    python3 -m camlpyrun.client SOCKET [ARG...]

runs the server's program with the given arguments, in the current
directory and environment, with this process's standard input, output and
error; exits with the program's exit status. Kept small: it starts in a
few tens of milliseconds.

From Python, main(argv, argv0) also sets the program name, Sys.argv.(0)
(see bootstrap/bin/ocamlc).
"""

import json
import os
import socket
import struct
import sys


def main(argv, argv0=None):
    if len(argv) < 2:
        print("usage: python3 -m camlpyrun.client SOCKET [ARG...]",
              file=sys.stderr)
        return 2
    request = json.dumps({"cwd": os.getcwd(), "args": argv[2:],
                          "argv0": argv0, "env": dict(os.environ)}).encode()
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    s.connect(argv[1])
    message = struct.pack(">I", len(request)) + request
    sent = socket.send_fds(s, [message], [0, 1, 2])
    if sent < len(message):
        s.sendall(message[sent:])
    status = b""
    while len(status) < 4:
        chunk = s.recv(4 - len(status))
        if not chunk:
            print("camlpyrun client: the server closed the connection",
                  file=sys.stderr)
            return 2
        status += chunk
    return struct.unpack(">i", status)[0]


if __name__ == "__main__":
    sys.exit(main(sys.argv))
