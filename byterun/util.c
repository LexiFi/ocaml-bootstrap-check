/* See util.h. */

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "util.h"

void *xmalloc(size_t size)
{
  void *p = calloc(1, size == 0 ? 1 : size);
  if (p == NULL) {
    fprintf(stderr, "byterun: out of memory\n");
    exit(2);
  }
  return p;
}

char *copy_bytes(const char *s, size_t length)
{
  char *c = xmalloc(length + 1);
  memcpy(c, s, length);
  c[length] = '\0';
  return c;
}

char *copy_string(const char *s)
{
  return copy_bytes(s, strlen(s));
}

char *concat(const char *s1, const char *s2)
{
  size_t n1 = strlen(s1), n2 = strlen(s2);
  char *c = xmalloc(n1 + n2 + 1);
  memcpy(c, s1, n1);
  memcpy(c + n1, s2, n2 + 1);
  return c;
}

void push(struct pointers *a, void *item)
{
  if (a->length == a->size) {
    int size = a->size == 0 ? 4 : 2 * a->size;
    void **items = xmalloc(size * sizeof *items);
    if (a->length > 0) memcpy(items, a->items, a->length * sizeof *items);
    a->items = items;     /* (the old array is not freed) */
    a->size = size;
  }
  a->items[a->length++] = item;
}
