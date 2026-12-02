/* See runtime.h. */

#include <execinfo.h>
#include <malloc.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#include "runtime.h"

#include <caml/address_class.h>
#include <caml/alloc.h>
#include <caml/backtrace.h>
#include <caml/codefrag.h>
#include <caml/custom.h>
#include <caml/domain.h>
#include <caml/domain_state.h>
#include <caml/fiber.h>
#include <caml/gc_ctrl.h>
#include <caml/misc.h>
#include <caml/osdeps.h>
#include <caml/shared_heap.h>
#include <caml/prims.h>
#include <caml/startup_aux.h>
#include <caml/sys.h>
#include <caml/version.h>

/* The size of the minor heap, in words: 1G words, 8 GB of address space.
   It is only reserved: memory is used as it is touched. */
#ifndef ARENA_WORDS
#define ARENA_WORDS "1G"
#endif

/* -- The guard --------------------------------------------------------- */

/* Called by the runtime when it starts a minor collection (which moves
   young values) or a slice of a major one (which frees what it does not
   see). We hold values without telling the runtime: either would leave
   us with dangling pointers. */
static void gc_forbidden(void)
{
  fprintf(stderr,
          "byterun: the OCaml runtime started a garbage collection "
          "(%zu bytes allocated): stopping. See byterun/README.md.\n",
          arena_used());
  /* where (for byterun's developers) */
  void *frames[64];
  backtrace_symbols_fd(frames, backtrace(frames, 64), 2);
  abort();
}

/* With BYTERUN_STATS set: the memory used, at exit (for byterun's
   developers). */
static caml_domain_state *stats_state;  /* (exit may be in another thread) */

static void print_stats(void)
{
  struct mallinfo2 m = mallinfo2();
  size_t arena = (char *) stats_state->young_end
    - (char *) stats_state->young_ptr;
  long rss = 0;
  FILE *f = fopen("/proc/self/statm", "r");
  if (f != NULL) {
    long size;
    if (fscanf(f, "%ld %ld", &size, &rss) != 2) rss = 0;
    fclose(f);
  }
  fprintf(stderr, "[byterun] arena (minor heap) %zu MB, major heap %zu MB, "
          "malloc %zu MB (and %zu MB mapped), resident %ld MB\n",
          arena >> 20,
          (size_t) caml_heap_size(stats_state->shared_heap) >> 20,
          m.uordblks >> 20, m.hblkhd >> 20,
          rss * sysconf(_SC_PAGESIZE) >> 20);
}

/* -- Starting the runtime ---------------------------------------------- */

/* The predefined exceptions, in the order of runtime/caml/fail.h, where
   the runtime finds them: the first fields of caml_global_data (in
   bytecode, the program's global data). Each is an exception slot: a
   block with Object_tag holding its name and its id, -1, -2... as the
   compiler numbers them (Symtable). */
static const char *predefined_exceptions[] = {
  "Out_of_memory", "Sys_error", "Failure", "Invalid_argument",
  "End_of_file", "Division_by_zero", "Not_found", "Match_failure",
  "Stack_overflow", "Sys_blocked_io", "Assert_failure",
  "Undefined_recursive_module", NULL
};

static void init_predefined_exceptions(void)
{
  int n = 0;
  while (predefined_exceptions[n] != NULL) n++;
  value data = caml_alloc(n, 0);
  for (int i = 0; i < n; i++) {
    value slot = caml_alloc_small(2, Object_tag);
    Field(slot, 0) = caml_copy_string(predefined_exceptions[i]);
    Field(slot, 1) = Val_long(-1 - i);
    Store_field(data, i, slot);
  }
  caml_modify_generational_global_root(&caml_global_data, data);
}

value predefined_exception(int index)
{
  return Field(caml_global_data, index);
}

/* What runtime/startup_byt.c (caml_startup_code_exn) does, without the
   parts about bytecode: loading code and global data, the debugger. */
void runtime_init(char **argv)
{
  /* The runtime reads its parameters from OCAMLRUNPARAM: one domain (the
     minor heaps of all possible domains are reserved at once), a huge
     minor heap, and no limit on the memory of custom blocks (channels...)
     before the runtime asks for a collection. */
  setenv("OCAMLRUNPARAM", "d=1,s=" ARENA_WORDS ",n=" ARENA_WORDS, 1);
  caml_parse_ocamlrunparam();
  caml_startup_aux(0);
  caml_init_codefrag();
  caml_init_locale();
  caml_init_custom_operations();
  caml_init_os_params();
  caml_init_gc();
  Caml_state->external_raise = NULL;

  /* Sys.executable_name is the program name, argv[0] (camlpyrun does
     the same); there is no Sys.proc_self_exe. */
#if OCAML_VERSION >= 50500
  caml_sys_init(NULL, argv[0], argv);
#else
  caml_sys_init(argv[0], argv);
#endif
  init_predefined_exceptions();
  /* (as bytecode does even without -g: there is then no debug
     information, but Printexc can convert an empty backtrace) */
  caml_init_debug_info();

  if (getenv("BYTERUN_STATS") != NULL) {
    stats_state = Caml_state;
    atexit(print_stats);
  }
  atomic_store(&caml_minor_gc_begin_hook, gc_forbidden);
  atomic_store(&caml_major_slice_begin_hook, gc_forbidden);
}

/* (runtime/sys.c, a primitive without a header) */
CAMLextern value caml_sys_modify_argv(value new_argv);

void set_argv(char **argv)
{
#if OCAML_VERSION >= 50500
  caml_init_exe_name(NULL, argv[0]);
#else
  caml_init_exe_name(argv[0]);
#endif
  caml_sys_modify_argv(caml_alloc_array(caml_copy_string,
                                        (char const **) argv));
}

int runtime_fork(void)
{
  pid_t pid = fork();
  if (pid == 0) caml_atfork_hook();
  return pid;
}

size_t arena_used(void)
{
  return (char *) Caml_state->young_end - (char *) Caml_state->young_ptr;
}

/* -- Primitives -------------------------------------------------------- */

/* Array.make: as runtime/array.c (caml_make_vect, in all versions), but
   for an array too big for the minor heap whose initial value is in the
   minor heap, the runtime empties the minor heap first (so that the
   array, in the major heap, does not point to it): here, where nothing is
   collected, the array can point to it. */
static value uniform_array_make(value len, value init)
{
  mlsize_t size = Long_val(len);
  if (size == 0) return Atom(0);
  if (size > Max_wosize) caml_invalid_argument("Array.make");
  value res = size <= Max_young_wosize ? caml_alloc_small(size, 0)
                                       : caml_alloc_shr(size, 0);
  for (mlsize_t i = 0; i < size; i++) Field(res, i) = init;
  return res;
}

/* (a float array if the initial value is a float) */
static value array_make(value len, value init)
{
  if (!(Is_block(init) && Tag_val(init) == Double_tag))
    return uniform_array_make(len, init);
  mlsize_t size = Long_val(len);
  if (size == 0) return Atom(0);
  if (size > Max_wosize / Double_wosize) caml_invalid_argument("Array.make");
  value res = caml_alloc(size * Double_wosize, Double_array_tag);
  for (mlsize_t i = 0; i < size; i++)
    Store_double_flat_field(res, i, Double_val(init));
  return res;
}

/* The primitives byterun has its own version of. */
static struct { const char *name; c_primitive fn; } replaced[] = {
  {"caml_make_vect", (c_primitive) array_make},
  {"caml_array_make", (c_primitive) array_make},
  {"caml_uniform_array_make", (c_primitive) uniform_array_make},
  {NULL, NULL}
};

/* runtime/prims.c (generated by the build from the list of primitives)
   has them all, with their names. */
c_primitive find_primitive(const char *name)
{
  for (int i = 0; replaced[i].name != NULL; i++)
    if (strcmp(replaced[i].name, name) == 0) return replaced[i].fn;
  for (int i = 0; caml_names_of_builtin_cprim[i] != NULL; i++)
    if (strcmp(caml_names_of_builtin_cprim[i], name) == 0)
      return caml_builtin_cprim[i];
  return NULL;
}

value call_primitive(c_primitive f, int arity, value *args)
{
  switch (arity) {
  case 1: return ((value (*)(value)) f)(args[0]);
  case 2: return ((value (*)(value, value)) f)(args[0], args[1]);
  case 3: return ((value (*)(value, value, value)) f)
      (args[0], args[1], args[2]);
  case 4: return ((value (*)(value, value, value, value)) f)
      (args[0], args[1], args[2], args[3]);
  case 5: return ((value (*)(value, value, value, value, value)) f)
      (args[0], args[1], args[2], args[3], args[4]);
  default: return ((value (*)(value *, int)) f)(args, arity);
  }
}

/* -- Exceptions -------------------------------------------------------- */

void begin_try(struct handler *h)
{
  h->context.jmp = &h->jmp;
  h->context.local_roots = Caml_state->local_roots;
  h->context.exn_bucket = &h->exn;
  h->previous = Caml_state->external_raise;
  Caml_state->external_raise = &h->context;
}

void end_try(struct handler *h)
{
  Caml_state->external_raise = h->previous;
}
