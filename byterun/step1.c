/* Step 1 (see README.md): OCaml's runtime as a library, with memory that is
   never freed. Checks, in order:

   1. calling primitives by name: writing to stdout;
   2. an exception raised by the runtime (int_of_string "abc"), caught;
   3. compare and Hashtbl.hash on values we allocated;
   4. input_value on the .cmi files given on the command line (the
      runtime's largest allocations in a compilation);
   5. allocating many small blocks (--alloc MB), without any collection.

   Usage: step1 [--alloc MB] [FILE.cmi...]

   If the runtime starts a collection, the guard stops the process (see
   runtime.c). Getting to the end means it did not. */

#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "runtime.h"

#include <caml/printexc.h>

static value call(const char *name, int arity, value *args)
{
  c_primitive f = find_primitive(name);
  if (f == NULL) {
    fprintf(stderr, "no primitive %s\n", name);
    exit(2);
  }
  return call_primitive(f, arity, args);
}

static value call1(const char *name, value a)
{
  return call(name, 1, &a);
}

static value call2(const char *name, value a, value b)
{
  value args[2] = {a, b};
  return call(name, 2, args);
}

static value stdout_channel;

static void print(const char *s)
{
  value str = caml_copy_string(s);
  value args[4] = {stdout_channel, str, Val_int(0), Val_long(strlen(s))};
  call("caml_ml_output", 4, args);
  call1("caml_ml_flush", stdout_channel);
}

/* The memory used by the process (VmRSS), in MB. */
static long rss_mb(void)
{
  FILE *f = fopen("/proc/self/status", "r");
  char line[256];
  long kb = -1;
  while (f != NULL && fgets(line, sizeof line, f) != NULL)
    if (sscanf(line, "VmRSS: %ld kB", &kb) == 1) break;
  if (f != NULL) fclose(f);
  return kb / 1024;
}

static void report(const char *what)
{
  char line[200];
  snprintf(line, sizeof line, "  %s: arena %zu MB, RSS %ld MB\n",
           what, arena_used() >> 20, rss_mb());
  print(line);
}

/* 4. All the values of a .cmi file (after its magic number). */
static int read_cmi(const char *path)
{
  int fd = open(path, O_RDONLY);
  if (fd < 0) { perror(path); return 0; }
  value ch = call1("caml_ml_open_descriptor_in", Val_int(fd));
  call2("caml_ml_seek_in", ch, Val_long(12));
  int n = 0;
  for (;;) {
    struct handler h;
    if (TRY(h)) {
      call1("caml_input_value", ch);
      end_try(&h);
      n++;
    } else {
      end_try(&h);
      break;                    /* End_of_file */
    }
  }
  call1("caml_ml_close_channel", ch);
  return n;
}

int main(int argc, char **argv)
{
  long alloc_mb = 0;
  int first_file = 1;
  if (argc > 2 && strcmp(argv[1], "--alloc") == 0) {
    alloc_mb = atol(argv[2]);
    first_file = 3;
  }
  runtime_init(argv);

  /* 1. */
  stdout_channel = call1("caml_ml_open_descriptor_out", Val_int(1));
  print("1. primitives: hello from caml_ml_output\n");

  /* 2. */
  struct handler h;
  if (TRY(h)) {
    call1("caml_int_of_string", caml_copy_string("abc"));
    end_try(&h);
    print("2. exceptions: NOT raised\n");
  } else {
    end_try(&h);
    char *text = caml_format_exception(h.exn);
    print("2. exceptions: caught ");
    print(text);
    print("\n");
  }

  /* 3. (1, "a") against (1, "b"), and the hash of (1, "a") */
  value a = caml_alloc_small(2, 0);
  Field(a, 0) = Val_int(1);
  Field(a, 1) = caml_copy_string("a");
  value b = caml_alloc_small(2, 0);
  Field(b, 0) = Val_int(1);
  Field(b, 1) = caml_copy_string("b");
  value hash_args[4] = {Val_int(10), Val_int(100), Val_int(0), a};
  char line[200];
  snprintf(line, sizeof line,
           "3. compare (1, \"a\") (1, \"b\") = %ld, Hashtbl.hash (1, \"a\") = %ld\n",
           Long_val(call2("caml_compare", a, b)),
           Long_val(call("caml_hash", 4, hash_args)));
  print(line);

  /* 4. */
  int files = 0, values = 0;
  for (int i = first_file; i < argc; i++) {
    values += read_cmi(argv[i]);
    files++;
  }
  snprintf(line, sizeof line, "4. input_value: %d values from %d files\n",
           values, files);
  print(line);
  report("after reading them");

  /* 5. A list of blocks of 3 words (header and two fields), kept alive. */
  value list = Val_int(0);
  long blocks = alloc_mb * 1024 * 1024 / (3 * sizeof(value));
  for (long i = 0; i < blocks; i++) {
    value cell = caml_alloc_small(2, 0);
    Field(cell, 0) = Val_long(i);
    Field(cell, 1) = list;
    list = cell;
  }
  long length = 0;
  for (value l = list; l != Val_int(0); l = Field(l, 1)) length++;
  snprintf(line, sizeof line, "5. allocation: a list of %ld blocks\n",
           length);
  print(line);
  report("after allocating it");

  print("No garbage collection happened.\n");
  return 0;
}
