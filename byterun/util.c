/* See util.h. */

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "util.h"

void *heap_alloc(size_t size)
{
  void *p = calloc(1, size == 0 ? 1 : size);
  if (p == NULL) {
    fprintf(stderr, "byterun: out of memory\n");
    exit(2);
  }
  return p;
}

/* The arena: chunks of ARENA_CHUNK bytes (zeroed: calloc), used from the
   start up. Blocks are aligned on 8 bytes (pointers, doubles), which is
   enough for everything here. Blocks larger than ARENA_LARGE are
   allocated on their own. */
#define ARENA_CHUNK ((size_t) 64 << 20)
#define ARENA_LARGE (ARENA_CHUNK / 16)

static char *arena_next, *arena_end;

void *xmalloc(size_t size)
{
  size = size == 0 ? 8 : (size + 7) & ~(size_t) 7;
  if (size > ARENA_LARGE) return heap_alloc(size);
  if ((size_t) (arena_end - arena_next) < size) {
    arena_next = heap_alloc(ARENA_CHUNK);
    arena_end = arena_next + ARENA_CHUNK;
  }
  void *p = arena_next;
  arena_next += size;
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

/* -- Tables with string keys ----------------------------------------------- */

/* Open addressing: `slots` holds indices + 1 into the entries (0: empty);
   the entries are in the order they were added. */
struct table {
  int length, size;           /* entries */
  const char **keys;
  void **values;
  int n_slots;
  int *slots;
};

static unsigned long hash_string(const char *s)
{
  unsigned long h = 5381;
  for (; *s; s++) h = h * 33 + (unsigned char) *s;
  return h;
}

struct table *new_table(void)
{
  struct table *t = xmalloc(sizeof *t);
  t->n_slots = 8;
  t->slots = heap_alloc(t->n_slots * sizeof *t->slots);
  return t;
}

/* The slot of `key`: where it is, or the empty one where it would go. */
static int find_slot(struct table *t, const char *key)
{
  int i = hash_string(key) & (t->n_slots - 1);
  while (t->slots[i] != 0 && strcmp(t->keys[t->slots[i] - 1], key) != 0)
    i = (i + 1) & (t->n_slots - 1);
  return i;
}

int table_get(struct table *t, const char *key, void **result)
{
  int i = find_slot(t, key);
  if (t->slots[i] == 0) return 0;
  if (result != NULL) *result = t->values[t->slots[i] - 1];
  return 1;
}

int table_has(struct table *t, const char *key)
{
  return table_get(t, key, NULL);
}

static void grow_slots(struct table *t)
{
  t->n_slots *= 2;
  free(t->slots);
  t->slots = heap_alloc(t->n_slots * sizeof *t->slots);
  for (int e = 0; e < t->length; e++) t->slots[find_slot(t, t->keys[e])] = e + 1;
}

void table_set(struct table *t, const char *key, void *v)
{
  int i = find_slot(t, key);
  if (t->slots[i] != 0) {
    t->values[t->slots[i] - 1] = v;
    return;
  }
  if (t->length == t->size) {
    int size = t->size == 0 ? 4 : 2 * t->size;
    const char **keys = heap_alloc(size * sizeof *keys);
    void **values = heap_alloc(size * sizeof *values);
    if (t->length > 0) {
      memcpy(keys, t->keys, t->length * sizeof *keys);
      memcpy(values, t->values, t->length * sizeof *values);
    }
    free(t->keys);
    free(t->values);
    t->keys = keys;
    t->values = values;
    t->size = size;
  }
  t->keys[t->length] = key;
  t->values[t->length] = v;
  t->length++;
  t->slots[i] = t->length;
  if (2 * t->length > t->n_slots) grow_slots(t);
}

void table_update(struct table *t, struct table *from)
{
  for (int i = 0; i < from->length; i++) table_set(t, from->keys[i], from->values[i]);
}

int table_length(struct table *t) { return t->length; }
const char *table_key(struct table *t, int i) { return t->keys[i]; }
void *table_value(struct table *t, int i) { return t->values[i]; }

/* -- Maps with pointer keys ------------------------------------------------- */

struct ptrmap {
  int length, n_slots;
  const void **keys;
  void **values;
};

struct ptrmap *new_ptrmap(void)
{
  struct ptrmap *m = xmalloc(sizeof *m);
  m->n_slots = 16;
  m->keys = heap_alloc(m->n_slots * sizeof *m->keys);
  m->values = heap_alloc(m->n_slots * sizeof *m->values);
  return m;
}

static int ptr_slot(const void **keys, int n_slots, const void *key)
{
  unsigned long h = (unsigned long) key;
  int i = (h ^ (h >> 17)) & (n_slots - 1);
  while (keys[i] != NULL && keys[i] != key) i = (i + 1) & (n_slots - 1);
  return i;
}

int ptrmap_get(struct ptrmap *m, const void *key, void **result)
{
  int i = ptr_slot(m->keys, m->n_slots, key);
  if (m->keys[i] == NULL) return 0;
  *result = m->values[i];
  return 1;
}

void ptrmap_set(struct ptrmap *m, const void *key, void *v)
{
  int i = ptr_slot(m->keys, m->n_slots, key);
  if (m->keys[i] == NULL) {
    if (2 * (m->length + 1) > m->n_slots) {
      int n = 2 * m->n_slots;
      const void **keys = heap_alloc(n * sizeof *keys);
      void **values = heap_alloc(n * sizeof *values);
      for (int j = 0; j < m->n_slots; j++)
        if (m->keys[j] != NULL) {
          int k = ptr_slot(keys, n, m->keys[j]);
          keys[k] = m->keys[j];
          values[k] = m->values[j];
        }
      free(m->keys);
      free(m->values);
      m->keys = keys;
      m->values = values;
      m->n_slots = n;
      i = ptr_slot(m->keys, m->n_slots, key);
    }
    m->keys[i] = key;
    m->length++;
  }
  m->values[i] = v;
}
