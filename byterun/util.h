/* Small helpers shared by the front end: memory, which is never freed (see
   README.md), strings, and growing arrays. */

#ifndef BYTERUN_UTIL_H
#define BYTERUN_UTIL_H

#include <stddef.h>

/* malloc, but stop the process if there is no memory; zeroed. */
void *xmalloc(size_t size);

/* A copy of `length` bytes, with a '\0' after them. */
char *copy_bytes(const char *s, size_t length);
char *copy_string(const char *s);

/* s1 followed by s2, as a new string. */
char *concat(const char *s1, const char *s2);

/* A growing array of pointers. */
struct pointers {
  int length, size;
  void **items;
};

void push(struct pointers *a, void *item);

#endif
