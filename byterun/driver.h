/* Loading compilation units: a translation of camlpyrun/driver.py (see its
   docstring) and deps.py.

   A program is a list of .ml files, given in link order (each file may
   only refer to the files before it). A .mli file without an
   implementation (a unit that only defines types) can be given too. Each
   file foo.ml is a compilation unit, the module Foo; if a file foo.mli
   exists next to it, it is the interface of the unit, which then only
   exports what the interface lists. As in OCaml, the code of the units
   runs in order, and units are looked up after all other names.

   Programs are linked with the standard library, from the sources of the
   OCaml distribution. As ocamlc does, only the units of the standard
   library the program uses are linked (see deps.c), in their link order,
   before the program; std_exit.ml is linked last (it runs the at_exit
   functions, which flush the output channels). */

#ifndef BYTERUN_DRIVER_H
#define BYTERUN_DRIVER_H

#include "env.h"

/* The set of module names at the head of paths in the items (deps.c). */
struct strings *free_module_names(struct list *items);

/* Run the program made of the given .ml files, in that order, with the
   standard library from `stdlib_dir` (stdlib/ of the OCaml sources).
   Returns its exit status, reporting an uncaught exception as the OCaml
   runtime does. (The program's command line, Sys.argv, is set by
   runtime_init.) */
int run_files(int n, char **paths, const char *stdlib_dir);

#endif
