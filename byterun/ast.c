/* See ast.h. */

#include <string.h>

#include "ast.h"
#include "util.h"

#define NODE_NAME(name) #name,
const char *node_kind_name[] = { NODE_KINDS(NODE_NAME) };
#undef NODE_NAME

struct node *new_node(enum node_kind kind)
{
  struct node *n = xmalloc(sizeof *n);
  n->kind = kind;
  return n;
}

void list_push(struct list *l, struct node *n)
{
  if (l->length == l->size) {
    int size = l->size == 0 ? 4 : 2 * l->size;
    struct node **items = xmalloc(size * sizeof *items);
    if (l->length > 0) memcpy(items, l->items, l->length * sizeof *items);
    l->items = items;     /* (the old array is not freed) */
    l->size = size;
  }
  l->items[l->length++] = n;
}

void strings_push(struct strings *s, const char *item)
{
  if (s->length == s->size) {
    int size = s->size == 0 ? 4 : 2 * s->size;
    const char **items = xmalloc(size * sizeof *items);
    if (s->length > 0) memcpy(items, s->items, s->length * sizeof *items);
    s->items = items;
    s->size = size;
  }
  s->items[s->length++] = item;
}
