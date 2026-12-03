/* Small helpers shared by the front end: memory, strings, and growing
   arrays. */

#ifndef BYTERUN_UTIL_H
#define BYTERUN_UTIL_H

#include <stddef.h>

/* Memory, zeroed (the process stops if there is none). Most of it is
   never freed (see README.md): xmalloc takes it from an arena, as a
   pointer that moves forward, without what malloc adds to each block.
   What is freed (with free) comes from heap_alloc (malloc). */
void *xmalloc(size_t size);
void *heap_alloc(size_t size);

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

/* A table with string keys, which remembers the order in which keys were
   added (as a Python dict). Values are pointers (or OCaml values, cast). */
struct table;
struct table *new_table(void);
/* 1 and the value in *result if `key` is in the table, else 0. */
int table_get(struct table *t, const char *key, void **result);
int table_has(struct table *t, const char *key);
void table_set(struct table *t, const char *key, void *v);
/* All the entries of `from` into `t` (Python's update). */
void table_update(struct table *t, struct table *from);
/* The entries, in order: for (i = 0; i < table_length(t); i++) ... */
int table_length(struct table *t);
const char *table_key(struct table *t, int i);
void *table_value(struct table *t, int i);

/* A map with pointer keys (a Python dict keyed by id(object)). */
struct ptrmap;
struct ptrmap *new_ptrmap(void);
int ptrmap_get(struct ptrmap *m, const void *key, void **result);
void ptrmap_set(struct ptrmap *m, const void *key, void *v);

#endif
