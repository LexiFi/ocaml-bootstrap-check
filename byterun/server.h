/* Running a program many times without paying for its initialisation
   each time: a translation of camlpyrun/server.py and client.py (Unix
   only).

   Running the compiler means loading and initialising its ~140 units
   before compiling anything, and a build runs it hundreds of times.
   Instead:

     byterun --serve SOCKET [OPTIONS] FILE.ml...

   runs all the units of the program but the last one (e.g. driver/main.ml
   for ocamlc, whose initialisation runs the compiler), then waits for
   clients on the Unix socket SOCKET. For each client,

     byterun --client SOCKET [--argv0 NAME] [ARG...]

   it forks: the child process, in exactly the state of a fresh process
   after the initialisation, runs the last unit and std_exit.ml with the
   client's arguments (and program name, Sys.argv.(0): by default the
   server's), working directory, environment, standard input, output and
   error (passed over the socket), and sends back its exit status.
   Children run in parallel (e.g. with make -j).

   The environment and working directory the program sees during its
   initialisation are the server's.

   The request, after its length (4 bytes, big-endian): NUL-terminated
   strings, the working directory, the program name (empty: the server's),
   the number of arguments (in decimal), the arguments, then the
   environment ("NAME=VALUE"), to the end. The client's file descriptors
   0, 1, 2 come with it (SCM_RIGHTS). The reply: the exit status (4 bytes,
   big-endian). */

#ifndef BYTERUN_SERVER_H
#define BYTERUN_SERVER_H

#include "driver.h"

/* Serve the program `p` (prepared, nothing run) as `name`, on the socket
   `path`: returns only if its initialisation fails (its exit status). */
int serve(const char *path, struct program *p, const char *name);

/* The client: argv is SOCKET [--argv0 NAME] ARG... Returns the exit
   status of the program. */
int client(int argc, char **argv);

#endif
