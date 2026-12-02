/* The command line (a translation of camlpyrun/__main__.py):

     byterun [--stdlib DIR] [--hints FILE] [--argv0 NAME]
             FILE.ml... [-- ARG...]
     byterun --serve SOCKET [--stdlib DIR] [--hints FILE] [--argv0 NAME]
             FILE.ml...
     byterun --client SOCKET [--argv0 NAME] [ARG...]

   Runs the program made of the given .ml files, in link order (see
   driver.h), with the standard library from the OCaml sources in DIR
   (default: ocaml/stdlib next to byterun/). The ARGs are the program's
   command-line arguments (Sys.argv; --argv0: the program name, by default
   the last file without .ml). --hints: see disambiguate.h, load_hints.
   --serve and --client: see server.h. */

#include <limits.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#include "driver.h"
#include "compile.h"
#include "disambiguate.h"
#include "server.h"

#include <caml/sys.h>
#include <caml/version.h>

/* OCaml programs recurse deeply (e.g. List.map on a long list): the
   interpreter runs in a thread with a big stack (virtual memory, only
   used if needed). */
#define STACK_SIZE ((size_t) 1 << 30)

static struct {
  int n_files;
  char **files;
  char **argv;                  /* Sys.argv: the name, the arguments */
  const char *stdlib;
  const char *serve;            /* --serve: the socket */
  int status;
} program;

static void *interpreter(void *unused)
{
  /* (the runtime's state is per thread: it is started in this one) */
  runtime_init(program.argv);
  set_stack_limit(STACK_SIZE);
#if OCAML_VERSION >= 50500
  /* (OCaml >= 5.5: the default of the compiler's standard library,
     Config.standard_library_default, comes from the runtime) */
  caml_standard_library_default = (char *) program.stdlib;
#endif
  if (program.serve != NULL)
    program.status = serve(program.serve,
                           prepare(program.n_files, program.files,
                                   program.stdlib),
                           program.argv[0]);
  else
    program.status = run_files(program.n_files, program.files,
                               program.stdlib);
  return NULL;
}

/* ocaml/stdlib in the repository: next to the directory of byterun. */
static const char *default_stdlib(void)
{
  char exe[PATH_MAX];
  ssize_t n = readlink("/proc/self/exe", exe, sizeof exe - 1);
  if (n <= 0) return "ocaml/stdlib";
  exe[n] = '\0';
  *strrchr(exe, '/') = '\0';
  return concat(exe, "/../ocaml/stdlib");
}

static int usage(void)
{
  fprintf(stderr, "usage: byterun [--stdlib DIR] [--hints FILE] "
          "[--argv0 NAME] FILE.ml... [-- ARG...]\n"
          "       byterun --serve SOCKET [--stdlib DIR] [--hints FILE] "
          "[--argv0 NAME] FILE.ml...\n"
          "       byterun --client SOCKET [--argv0 NAME] [ARG...]\n");
  return 2;
}

int main(int argc, char **argv)
{
  if (argc >= 2 && strcmp(argv[1], "--client") == 0)
    return client(argc - 2, argv + 2);
  const char *argv0 = NULL;
  program.stdlib = default_stdlib();
  int i = 1;
  for (; i < argc && strncmp(argv[i], "--", 2) == 0 && argv[i][2] != '\0';
       i += 2) {
    if (i + 1 >= argc) return usage();
    if (strcmp(argv[i], "--stdlib") == 0) program.stdlib = argv[i + 1];
    else if (strcmp(argv[i], "--hints") == 0) load_hints(argv[i + 1]);
    else if (strcmp(argv[i], "--argv0") == 0) argv0 = argv[i + 1];
    else if (strcmp(argv[i], "--serve") == 0) program.serve = argv[i + 1];
    else return usage();
  }
  program.files = argv + i;
  while (i < argc && strcmp(argv[i], "--") != 0) i++;
  program.n_files = argv + i - program.files;
  if (program.n_files == 0) return usage();
  if (program.serve != NULL && i < argc) return usage();
  int n_args = i < argc ? argc - i - 1 : 0;
  program.argv = xmalloc((n_args + 2) * sizeof(char *));
  program.argv[0] = (char *) (argv0 != NULL ? argv0
                     : strip_extension(program.files[program.n_files - 1]));
  for (int k = 0; k < n_args; k++) program.argv[k + 1] = argv[i + 1 + k];

  pthread_attr_t attr;
  pthread_t thread;
  pthread_attr_init(&attr);
  pthread_attr_setstacksize(&attr, STACK_SIZE);
  if (pthread_create(&thread, &attr, interpreter, NULL) != 0) {
    fprintf(stderr, "byterun: cannot create the interpreter's thread\n");
    return 2;
  }
  pthread_join(thread, NULL);
  return program.status;
}
