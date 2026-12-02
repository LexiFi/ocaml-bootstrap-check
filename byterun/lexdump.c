/* lexdump [--positions] FILE...: print the tokens of each FILE, one per
   line, in the format of `python3 tools/compare_lexer.py --dump FILE` (see
   `describe` there), to compare this lexer with camlpyrun's. With
   --positions, each line also has the column after the token and its file
   (as set by line directives; - for the file given): line:col-end_col file
   KIND... */

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "lexer.h"

/* A string made printable and without spaces: bytes outside ! to ~, and
   the backslash, are written \xx (hexadecimal). */
static void print_escaped(struct bytes s)
{
  for (size_t i = 0; i < s.length; i++) {
    unsigned char c = s.data[i];
    if (c >= '!' && c <= '~' && c != '\\') putchar(c);
    else printf("\\%02x", c);
  }
}

static int positions = 0;
static const char *given_file;

static void describe(const struct token *t)
{
  if (positions)
    printf("%ld:%d-%d %s %s", t->line, t->col, t->end_col,
           t->file == given_file ? "-" : t->file, token_kind_name[t->kind]);
  else
    printf("%ld:%d %s", t->line, t->col, token_kind_name[t->kind]);
  if (t->text.data == NULL) {
    /* no value */
  } else if (t->kind == TK_INT || t->kind == TK_FLOAT) {
    printf(" %s ", t->text.data);
    if (t->modifier) putchar(t->modifier); else putchar('-');
  } else if (t->kind == TK_STRING) {
    putchar(' ');
    print_escaped(t->text);
    if (t->delim == NULL) printf(" -");
    else printf(" |%s|", t->delim);
  } else if (t->kind == TK_QUOTED_STRING_EXPR ||
             t->kind == TK_QUOTED_STRING_ITEM) {
    printf(" %s ", t->ext);
    print_escaped(t->text);
    printf(" |%s|", t->delim);
  } else {
    putchar(' ');
    print_escaped(t->text);
  }
  putchar('\n');
}

static char *read_file(const char *path, size_t *length)
{
  FILE *f = fopen(path, "rb");
  if (f == NULL) { perror(path); exit(2); }
  fseek(f, 0, SEEK_END);
  long n = ftell(f);
  fseek(f, 0, SEEK_SET);
  char *text = malloc(n + 1);
  if (text == NULL || fread(text, 1, n, f) != (size_t) n) {
    perror(path);
    exit(2);
  }
  fclose(f);
  text[n] = '\0';
  *length = n;
  return text;
}

int main(int argc, char **argv)
{
  int first = 1;
  if (argc > 1 && strcmp(argv[1], "--positions") == 0) {
    positions = 1;
    first = 2;
  }
  for (int i = first; i < argc; i++) {
    size_t length, count;
    char *text = read_file(argv[i], &length);
    given_file = argv[i];
    struct token *tokens = tokenize(text, length, argv[i], &count);
    for (size_t k = 0; k < count; k++) describe(&tokens[k]);
  }
  return 0;
}
