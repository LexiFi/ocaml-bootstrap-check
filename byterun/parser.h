/* The OCaml parser: a translation of camlpyrun/parser.py (recursive
   descent, with precedence climbing for infix operators; see its
   docstring for the grammar and the hints it records for the
   disambiguation of constructors and fields). A syntax error prints a
   message and exits. */

#ifndef BYTERUN_PARSER_H
#define BYTERUN_PARSER_H

#include "ast.h"

/* The items of a .ml file (structure items) or a .mli file (signature
   items); `file` is the name used in locations. */
struct list parse_implementation(const char *text, size_t length,
                                 const char *file);
struct list parse_interface(const char *text, size_t length,
                            const char *file);

#endif
