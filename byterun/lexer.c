/* See lexer.h. A translation of camlpyrun/lexer.py: each regular expression
   there is a scanning function here, with the same name in lower case
   (RE_IDENT: match_ident...), which returns the end of the match, or -1 if
   it does not match. Positions are byte offsets in the text. */

#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "lexer.h"

#define TOKEN_NAME(name) #name,
const char *token_kind_name[] = { TOKEN_KINDS(TOKEN_NAME) };
#undef TOKEN_NAME

/* -- Memory and strings ---------------------------------------------------- */

static void *xmalloc(size_t size)
{
  void *p = malloc(size);
  if (p == NULL) { fprintf(stderr, "out of memory\n"); exit(2); }
  return p;
}

/* A copy of `length` bytes, with a '\0' after them. */
static char *copy(const char *s, size_t length)
{
  char *c = xmalloc(length + 1);
  memcpy(c, s, length);
  c[length] = '\0';
  return c;
}

/* A growing buffer of bytes (for the contents of string literals). */
struct buffer { char *data; size_t length, size; };

static void buffer_add(struct buffer *b, const char *s, size_t length)
{
  if (b->length + length + 1 > b->size) {
    b->size = 2 * (b->length + length + 1);
    char *data = xmalloc(b->size);
    if (b->data != NULL) memcpy(data, b->data, b->length);
    b->data = data;       /* (the old one is not freed: see lexer.h) */
  }
  memcpy(b->data + b->length, s, length);
  b->length += length;
  b->data[b->length] = '\0';
}

static void buffer_add_char(struct buffer *b, char c)
{
  buffer_add(b, &c, 1);
}

/* -- Keywords -------------------------------------------------------------- */

static const struct { const char *name; enum token_kind kind; } keywords[] = {
  {"and", TK_AND}, {"as", TK_AS}, {"assert", TK_ASSERT},
  {"begin", TK_BEGIN}, {"class", TK_CLASS}, {"constraint", TK_CONSTRAINT},
  {"do", TK_DO}, {"done", TK_DONE}, {"downto", TK_DOWNTO},
  {"effect", TK_EFFECT}, {"else", TK_ELSE}, {"end", TK_END},
  {"exception", TK_EXCEPTION}, {"external", TK_EXTERNAL},
  {"false", TK_FALSE}, {"for", TK_FOR}, {"fun", TK_FUN},
  {"function", TK_FUNCTION}, {"functor", TK_FUNCTOR}, {"if", TK_IF},
  {"in", TK_IN}, {"include", TK_INCLUDE}, {"inherit", TK_INHERIT},
  {"initializer", TK_INITIALIZER}, {"lazy", TK_LAZY}, {"let", TK_LET},
  {"match", TK_MATCH}, {"method", TK_METHOD}, {"module", TK_MODULE},
  {"mutable", TK_MUTABLE}, {"new", TK_NEW}, {"nonrec", TK_NONREC},
  {"object", TK_OBJECT}, {"of", TK_OF}, {"open", TK_OPEN}, {"or", TK_OR},
  {"private", TK_PRIVATE}, {"rec", TK_REC}, {"sig", TK_SIG},
  {"struct", TK_STRUCT}, {"then", TK_THEN}, {"to", TK_TO},
  {"true", TK_TRUE}, {"try", TK_TRY}, {"type", TK_TYPE}, {"val", TK_VAL},
  {"virtual", TK_VIRTUAL}, {"when", TK_WHEN}, {"while", TK_WHILE},
  {"with", TK_WITH}, {NULL, TK_EOF}
};

/* Keywords that are lexed as infix operators. */
static const struct { const char *name; enum token_kind kind; }
keyword_operators[] = {
  {"lor", TK_INFIXOP3}, {"lxor", TK_INFIXOP3}, {"mod", TK_INFIXOP3},
  {"land", TK_INFIXOP3}, {"lsl", TK_INFIXOP4}, {"lsr", TK_INFIXOP4},
  {"asr", TK_INFIXOP4}, {NULL, TK_EOF}
};

/* The keyword `name`, or -1. */
static int keyword(const char *name)
{
  for (int i = 0; keywords[i].name != NULL; i++)
    if (strcmp(keywords[i].name, name) == 0) return keywords[i].kind;
  return -1;
}

static int keyword_operator(const char *name)
{
  for (int i = 0; keyword_operators[i].name != NULL; i++)
    if (strcmp(keyword_operators[i].name, name) == 0)
      return keyword_operators[i].kind;
  return -1;
}

/* -- Character classes, as in lexer.mll ------------------------------------ */

static int is_lowercase(int c) { return (c >= 'a' && c <= 'z') || c == '_'; }
static int is_upper(int c) { return c >= 'A' && c <= 'Z'; }
static int is_digit(int c) { return c >= '0' && c <= '9'; }
static int is_identstart(int c) { return is_lowercase(c) || is_upper(c); }
static int is_identchar(int c)
{
  return is_identstart(c) || c == '\'' || is_digit(c);
}
static int is_hex(int c)
{
  return is_digit(c) || (c >= 'a' && c <= 'f') || (c >= 'A' && c <= 'F');
}
static int is_blank(int c) { return c == ' ' || c == '\t' || c == '\f'; }
static int is_symbolchar(int c) { return c && strchr("!$%&*+-./:<=>?@^|~", c); }
static int is_dotsymbolchar(int c) { return c && strchr("!$%&*+-/:=>?@^|", c); }
static int is_symbolchar_or_hash(int c)
{
  return c && strchr("!$%&*+-./:<=>?@^|~#", c);
}
static int is_kwdopchar(int c) { return c && strchr("$&*+-/<=>@^|", c); }
static int is_literal_modifier(int c)
{
  return (c >= 'G' && c <= 'Z') || (c >= 'g' && c <= 'z');
}

/* -- The lexer -------------------------------------------------------------- */

struct lexer {
  const unsigned char *text;
  long length;
  const char *file;
  long pos;
  long line;
  long bol;             /* position of the beginning of the line */
  /* In a comment, strings are read only to be skipped, and escapes out of
     range are not errors (see char_for_code). */
  int in_comment;
};

static void error_at(struct lexer *lx, long pos, const char *format, ...)
{
  va_list args;
  fprintf(stderr, "%s:%ld:%ld: ", lx->file, lx->line, pos - lx->bol);
  va_start(args, format);
  vfprintf(stderr, format, args);
  va_end(args);
  fprintf(stderr, "\n");
  exit(2);
}

/* The byte at `pos`, or 0 at the end of the text. */
static int at(struct lexer *lx, long pos)
{
  return pos < lx->length ? lx->text[pos] : 0;
}

static int starts_with(struct lexer *lx, long pos, const char *s)
{
  long n = strlen(s);
  return pos + n <= lx->length && memcmp(lx->text + pos, s, n) == 0;
}

/* Record that a newline ends just before position `end`. */
static void newline(struct lexer *lx, long end)
{
  lx->line++;
  lx->bol = end;
}

/* -- Scanning functions (the regular expressions of lexer.py) ------------- */

/* NEWLINE: \r*\n */
static long match_newline(struct lexer *lx, long pos)
{
  while (at(lx, pos) == '\r') pos++;
  return at(lx, pos) == '\n' ? pos + 1 : -1;
}

/* One character of an extended identifier (an ASCII identifier character,
   or a UTF-8 sequence [\xc0-\xff][\x80-\xbf]*): its end, or -1. `first`:
   the first character (no digit or quote). */
static long match_identchar_ext(struct lexer *lx, long pos, int first)
{
  int c = at(lx, pos);
  if (pos >= lx->length) return -1;
  if (first ? is_identstart(c) : is_identchar(c)) return pos + 1;
  if (c >= 0xc0) {
    pos++;
    while (pos < lx->length && at(lx, pos) >= 0x80 && at(lx, pos) <= 0xbf)
      pos++;
    return pos;
  }
  return -1;
}

/* IDENT_EXT */
static long match_ident(struct lexer *lx, long pos)
{
  long end = match_identchar_ext(lx, pos, 1);
  if (end < 0) return -1;
  for (long next; (next = match_identchar_ext(lx, end, 0)) >= 0; )
    end = next;
  return end;
}

/* DELIM_EXT: ([a-zA-Z_] | UTF8)* (never fails) */
static long match_delim(struct lexer *lx, long pos)
{
  for (;;) {
    int c = at(lx, pos);
    if (pos < lx->length && (is_identstart(c))) pos++;
    else if (pos < lx->length && c >= 0xc0) {
      pos++;
      while (pos < lx->length && at(lx, pos) >= 0x80 && at(lx, pos) <= 0xbf)
        pos++;
    } else return pos;
  }
}

/* EXTATTRIDENT: IDENT_EXT (\. IDENT_EXT)* */
static long match_extattrident(struct lexer *lx, long pos)
{
  long end = match_ident(lx, pos);
  if (end < 0) return -1;
  while (at(lx, end) == '.') {
    long next = match_ident(lx, end + 1);
    if (next < 0) break;
    end = next;
  }
  return end;
}

/* RE_LETOP: (let|and) KWDOPCHAR DOTSYMBOLCHAR* */
static long match_letop(struct lexer *lx, long pos)
{
  if (!starts_with(lx, pos, "let") && !starts_with(lx, pos, "and"))
    return -1;
  pos += 3;
  if (!is_kwdopchar(at(lx, pos))) return -1;
  pos++;
  while (is_dotsymbolchar(at(lx, pos))) pos++;
  return pos;
}

/* Digits of a class, with underscores: d [d_]* (the first one is
   required); -1 if there is none. */
static long match_digits(struct lexer *lx, long pos, int (*digit)(int))
{
  if (!digit(at(lx, pos))) return -1;
  pos++;
  while (digit(at(lx, pos)) || at(lx, pos) == '_') pos++;
  return pos;
}

static int is_octal(int c) { return c >= '0' && c <= '7'; }
static int is_binary(int c) { return c == '0' || c == '1'; }

/* INT_LITERAL (without modifier) */
static long match_int(struct lexer *lx, long pos)
{
  int c1 = at(lx, pos + 1);
  if (at(lx, pos) == '0') {
    long end = -1;
    if (c1 == 'x' || c1 == 'X') end = match_digits(lx, pos + 2, is_hex);
    else if (c1 == 'o' || c1 == 'O') end = match_digits(lx, pos + 2, is_octal);
    else if (c1 == 'b' || c1 == 'B') end = match_digits(lx, pos + 2, is_binary);
    if (end >= 0) return end;
  }
  return match_digits(lx, pos, is_digit);
}

/* An optional exponent: e [+-]? digits (p for hexadecimal floats). */
static long match_exponent(struct lexer *lx, long pos, int letter)
{
  if (at(lx, pos) != letter && at(lx, pos) != letter - 'a' + 'A') return pos;
  long p = pos + 1;
  if (at(lx, p) == '+' || at(lx, p) == '-') p++;
  long end = match_digits(lx, p, is_digit);
  return end >= 0 ? end : pos;
}

/* FLOAT_LITERAL (without modifier). Hexadecimal digits after the point
   may start with an underscore ([0-9A-Fa-f_]*), as decimal ones. */
static long match_float(struct lexer *lx, long pos)
{
  int c1 = at(lx, pos + 1);
  if (at(lx, pos) == '0' && (c1 == 'x' || c1 == 'X')) {
    long end = match_digits(lx, pos + 2, is_hex);
    if (end >= 0) {
      if (at(lx, end) == '.') {
        end++;
        while (is_hex(at(lx, end)) || at(lx, end) == '_') end++;
      }
      return match_exponent(lx, end, 'p');
    }
  }
  long end = match_digits(lx, pos, is_digit);
  if (end < 0) return -1;
  if (at(lx, end) == '.') {
    end++;
    while (is_digit(at(lx, end)) || at(lx, end) == '_') end++;
  }
  return match_exponent(lx, end, 'e');
}

/* -- Tokens ----------------------------------------------------------------- */

static struct token make_token(struct lexer *lx, enum token_kind kind,
                               long start, long line, long bol)
{
  struct token t;
  memset(&t, 0, sizeof t);
  t.kind = kind;
  t.file = lx->file;
  t.line = line;
  t.col = start - bol;
  t.end_col = lx->pos - bol;
  return t;
}

/* A token whose value is the text from `start` to `end`. */
static struct token text_token(struct lexer *lx, enum token_kind kind,
                               long start, long end, long line, long bol)
{
  lx->pos = end;
  struct token t = make_token(lx, kind, start, line, bol);
  t.text.data = copy((const char *) lx->text + start, end - start);
  t.text.length = end - start;
  return t;
}

/* -- Identifiers ------------------------------------------------------------ */

/* Is the UTF-8 sequence s (n bytes) valid, as Python's decoder says? Sets
   *first to the first code point. */
static int valid_utf8(const unsigned char *s, long n, long *first)
{
  long i = 0;
  *first = -1;
  while (i < n) {
    int c = s[i];
    long cp, len;
    int lo = 0x80, hi = 0xbf;
    if (c < 0x80) { cp = c; len = 1; }
    else if (c >= 0xc2 && c <= 0xdf) { cp = c & 0x1f; len = 2; }
    else if (c >= 0xe0 && c <= 0xef) {
      cp = c & 0x0f; len = 3;
      if (c == 0xe0) lo = 0xa0;
      if (c == 0xed) hi = 0x9f;
    } else if (c >= 0xf0 && c <= 0xf4) {
      cp = c & 0x07; len = 4;
      if (c == 0xf0) lo = 0x90;
      if (c == 0xf4) hi = 0x8f;
    } else return 0;
    if (i + len > n) return 0;
    for (long k = 1; k < len; k++) {
      int d = s[i + k];
      if (d < (k == 1 ? lo : 0x80) || d > (k == 1 ? hi : 0xbf)) return 0;
      cp = (cp << 6) | (d & 0x3f);
    }
    if (*first < 0) *first = cp;
    i += len;
  }
  return 1;
}

/* Does the identifier start with a capital letter? (Non-ASCII ones: the
   Latin-9 capitals, as in the compiler's Misc.Utf8_lexeme.) */
static int is_capitalized(const char *name, long length)
{
  int c = (unsigned char) name[0];
  if (c < 0x80) return is_upper(c);
  long cp;
  if (!valid_utf8((const unsigned char *) name, length, &cp)) return 0;
  return (cp >= 0xc0 && cp <= 0xde && cp != 0xd7) || cp == 0x160 ||
    cp == 0x17d || cp == 0x152 || cp == 0x178 || cp == 0x1e9e;
}

/* -- Numbers ---------------------------------------------------------------- */

static struct token lex_number(struct lexer *lx, long start, long line,
                               long bol)
{
  long end_int = match_int(lx, start), end_float = match_float(lx, start);
  int has_int_modifier = is_literal_modifier(at(lx, end_int));
  int has_float_modifier = is_literal_modifier(at(lx, end_float));
  long mi = end_int + has_int_modifier, mf = end_float + has_float_modifier;
  /* The longest match; INT wins ties. */
  enum token_kind kind = mf > mi ? TK_FLOAT : TK_INT;
  long end = mf > mi ? mf : mi;
  int has_modifier = mf > mi ? has_float_modifier : has_int_modifier;
  if (end < lx->length && is_identchar(at(lx, end))) {
    long end2 = match_ident(lx, end);
    if (end2 < 0) end2 = end + 1;
    error_at(lx, lx->pos, "invalid literal %.*s", (int) (end2 - start),
             lx->text + start);
  }
  long lit_end = has_modifier ? end - 1 : end;
  struct token t = text_token(lx, kind, start, lit_end, line, bol);
  lx->pos = end;
  t.end_col = end - bol;
  t.modifier = has_modifier ? lx->text[end - 1] : 0;
  return t;
}

/* -- Symbols ---------------------------------------------------------------- */

/* Fixed symbolic tokens. When one of these and a pattern (lex_symbol)
   match the same length, the fixed token wins (as in lexer.mll, where
   these rules come first). */
static const struct { const char *text; int kind; } fixed_symbols[] = {
  {"&", TK_AMPERSAND}, {"&&", TK_AMPERAMPER}, {"`", TK_BACKQUOTE},
  {"(", TK_LPAREN}, {")", TK_RPAREN}, {"*", TK_STAR}, {",", TK_COMMA},
  {"->", TK_MINUSGREATER}, {".", TK_DOT}, {"..", TK_DOTDOT},
  {":", TK_COLON}, {"::", TK_COLONCOLON}, {":=", TK_COLONEQUAL},
  {":>", TK_COLONGREATER}, {";", TK_SEMI}, {";;", TK_SEMISEMI},
  {"<", TK_LESS}, {"<-", TK_LESSMINUS}, {"=", TK_EQUAL},
  {"[", TK_LBRACKET}, {"[|", TK_LBRACKETBAR}, {"[<", TK_LBRACKETLESS},
  {"[>", TK_LBRACKETGREATER}, {"]", TK_RBRACKET}, {"{", TK_LBRACE},
  {"{<", TK_LBRACELESS}, {"|", TK_BAR}, {"||", TK_BARBAR},
  {"|]", TK_BARRBRACKET}, {">", TK_GREATER}, {">]", TK_GREATERRBRACKET},
  {"}", TK_RBRACE}, {">}", TK_GREATERRBRACE}, {"[@", TK_LBRACKETAT},
  {"[@@", TK_LBRACKETATAT}, {"[@@@", TK_LBRACKETATATAT},
  {"[%", TK_LBRACKETPERCENT}, {"[%%", TK_LBRACKETPERCENTPERCENT},
  {"!", TK_BANG}, {"!=", TK_INFIXOP0}, {"+", TK_PLUS}, {"+.", TK_PLUSDOT},
  {"+=", TK_PLUSEQ}, {"-", TK_MINUS}, {"-.", TK_MINUSDOT},
  {"%", TK_PERCENT}, {"~", TK_TILDE}, {"?", TK_QUESTION}, {"#", TK_HASH},
  {"*)", -1},           /* special: only the '*' is consumed (a STAR) */
  {".~", -2},           /* special: reserved for MetaOCaml */
  {NULL, 0}
};

/* The longest fixed symbol at pos: its index in fixed_symbols, or -1. */
static int match_fixed(struct lexer *lx, long pos)
{
  int best = -1;
  size_t best_length = 0;
  for (int i = 0; fixed_symbols[i].text != NULL; i++) {
    size_t n = strlen(fixed_symbols[i].text);
    if (n > best_length && starts_with(lx, pos, fixed_symbols[i].text)) {
      best = i;
      best_length = n;
    }
  }
  return best;
}

/* The symbol patterns of lexer.py (SYMBOL_PATTERNS), in the order of
   lexer.mll; the longest match wins, the first one listed wins ties. Each
   returns the end of its match, or -1, and the position and end of the
   value (`value_start`, `value_end`: for labels and DOTOP, part of the
   match). */

/* ~(IDENTSTART IDENTCHAR*):  and  ?(LOWERCASE IDENTCHAR*): */
static long match_label(struct lexer *lx, long pos, int prefix,
                        int (*start)(int), long *vs, long *ve)
{
  if (at(lx, pos) != prefix || !start(at(lx, pos + 1))) return -1;
  long end = pos + 2;
  while (is_identchar(at(lx, end))) end++;
  if (at(lx, end) != ':') return -1;
  *vs = pos + 1;
  *ve = end;
  return end + 1;
}

/* ~\#(IDENT_EXT):  and  ?\#(IDENT_EXT): */
static long match_raw_label(struct lexer *lx, long pos, int prefix,
                            long *vs, long *ve)
{
  if (at(lx, pos) != prefix || at(lx, pos + 1) != '\\' ||
      at(lx, pos + 2) != '#')
    return -1;
  long end = match_ident(lx, pos + 3);
  if (end < 0 || at(lx, end) != ':') return -1;
  *vs = pos + 3;
  *ve = end;
  return end + 1;
}

/* A first character among `first`, then `min` or more characters of
   class `rest`. */
static long match_operator(struct lexer *lx, long pos, const char *first,
                           int (*rest)(int), int min)
{
  if (at(lx, pos) == 0 || !strchr(first, at(lx, pos))) return -1;
  long end = pos + 1;
  while (rest(at(lx, end))) end++;
  return end - (pos + 1) >= min ? end : -1;
}

/* \.(DOTSYMBOLCHAR SYMBOLCHAR*): DOTOP */
static long match_dotop(struct lexer *lx, long pos)
{
  if (at(lx, pos) != '.' || !is_dotsymbolchar(at(lx, pos + 1))) return -1;
  long end = pos + 2;
  while (is_symbolchar(at(lx, end))) end++;
  return end;
}

/* \*\* SYMBOLCHAR*: INFIXOP4 */
static long match_starstar(struct lexer *lx, long pos)
{
  if (!starts_with(lx, pos, "**")) return -1;
  long end = pos + 2;
  while (is_symbolchar(at(lx, end))) end++;
  return end;
}

/* The best match among the symbol patterns so far: its end (-1 if none),
   kind, value (from value_start to value_end), and whether it is a raw
   label (~\#name:). */
struct symbol_match {
  long end;
  enum token_kind kind;
  long value_start, value_end;
  int raw;
};

/* Keep the match (end, kind...) if it is longer than the best so far: the
   first pattern wins ties. */
static void consider(struct symbol_match *best, long end, enum token_kind kind,
                     long value_start, long value_end, int raw)
{
  if (end > best->end) {
    best->end = end;
    best->kind = kind;
    best->value_start = value_start;
    best->value_end = value_end;
    best->raw = raw;
  }
}

static struct token lex_symbol(struct lexer *lx, long start, long line,
                               long bol)
{
  struct symbol_match best = {-1, TK_EOF, start, start, 0};
  long end, vs = start, ve = start;
  /* The patterns, in order. Labels and DOTOP have part of the match as
     value, the others all of it. */
  end = match_label(lx, start, '~', is_identstart, &vs, &ve);
  consider(&best, end, TK_LABEL, vs, ve, 0);
  end = match_raw_label(lx, start, '~', &vs, &ve);
  consider(&best, end, TK_LABEL, vs, ve, 1);
  end = match_label(lx, start, '?', is_lowercase, &vs, &ve);
  consider(&best, end, TK_OPTLABEL, vs, ve, 0);
  end = match_raw_label(lx, start, '?', &vs, &ve);
  consider(&best, end, TK_OPTLABEL, vs, ve, 1);
  end = match_dotop(lx, start);
  consider(&best, end, TK_DOTOP, start + 1, end, 0);
  end = match_operator(lx, start, "!", is_symbolchar_or_hash, 1);
  consider(&best, end, TK_PREFIXOP, start, end, 0);
  end = match_operator(lx, start, "~?", is_symbolchar_or_hash, 1);
  consider(&best, end, TK_PREFIXOP, start, end, 0);
  end = match_operator(lx, start, "=<>|&$", is_symbolchar, 0);
  consider(&best, end, TK_INFIXOP0, start, end, 0);
  end = match_operator(lx, start, "@^", is_symbolchar, 0);
  consider(&best, end, TK_INFIXOP1, start, end, 0);
  end = match_operator(lx, start, "+-", is_symbolchar, 0);
  consider(&best, end, TK_INFIXOP2, start, end, 0);
  end = match_starstar(lx, start);
  consider(&best, end, TK_INFIXOP4, start, end, 0);
  end = match_operator(lx, start, "*/%", is_symbolchar, 0);
  consider(&best, end, TK_INFIXOP3, start, end, 0);
  end = match_operator(lx, start, "#", is_symbolchar_or_hash, 1);
  consider(&best, end, TK_HASHOP, start, end, 0);
  long best_end = best.end;

  int fixed = match_fixed(lx, start);
  long fixed_end = fixed < 0 ? -1 : start + strlen(fixed_symbols[fixed].text);
  if (fixed < 0 && best_end < 0)
    error_at(lx, start, "illegal character '%c'", at(lx, start));
  if (fixed_end >= best_end) {
    int kind = fixed_symbols[fixed].kind;
    if (kind == -2) error_at(lx, lx->pos, "\".~\" is reserved for use in MetaOCaml");
    if (kind == -1) {
      /* "*)" outside a comment: a warning, then lexed as STAR */
      lx->pos = start + 1;
      return make_token(lx, TK_STAR, start, line, bol);
    }
    if (kind == TK_INFIXOP0)                    /* "!=" */
      return text_token(lx, TK_INFIXOP0, start, fixed_end, line, bol);
    lx->pos = fixed_end;
    return make_token(lx, kind, start, line, bol);
  }
  if (best.kind == TK_LABEL || best.kind == TK_OPTLABEL) {
    char *name = copy((const char *) lx->text + best.value_start,
                      best.value_end - best.value_start);
    if (is_upper((unsigned char) name[0]))
      error_at(lx, lx->pos, "%s cannot be used as label name, it must "
               "start with a lowercase letter", name);
    if (keyword(name) >= 0 && !best.raw)
      error_at(lx, lx->pos, "%s is a keyword, it cannot be used as label "
               "name", name);
  }
  struct token t = text_token(lx, best.kind, best.value_start,
                              best.value_end, line, bol);
  lx->pos = best_end;
  t.col = start - bol;
  t.end_col = best_end - bol;
  return t;
}

/* -- Characters and strings --------------------------------------------- */

static char char_for_backslash(int c)
{
  switch (c) {
  case 'n': return '\n';
  case 'r': return '\r';
  case 'b': return '\b';
  case 't': return '\t';
  default: return c;
  }
}

static char char_for_code(struct lexer *lx, int code, const char *escape)
{
  if (code > 255) {
    if (lx->in_comment) return 'x';
    error_at(lx, lx->pos, "illegal backslash escape in string or character "
             "(\\%s): out of range", escape);
  }
  return code;
}

/* The value of `count` digits of base `base` at pos (they are known to be
   digits of that base). */
static int digits_value(struct lexer *lx, long pos, int count, int base)
{
  int v = 0;
  for (int i = 0; i < count; i++) {
    int c = at(lx, pos + i);
    int d = is_digit(c) ? c - '0' : (c | 0x20) - 'a' + 10;
    v = v * base + d;
  }
  return v;
}

static int all_of(struct lexer *lx, long pos, int count, int (*class)(int))
{
  for (int i = 0; i < count; i++)
    if (!class(at(lx, pos + i))) return 0;
  return 1;
}

/* RE_CHAR: a character literal at pos (a quote): its end, and its value in
   *c; -1 if there is none. */
static long match_char(struct lexer *lx, long pos, char *c)
{
  long p = pos + 1;
  int d = at(lx, p);
  long end = -1;
  if (d == '\r' || d == '\n') {
    long nl = match_newline(lx, p);
    if (nl >= 0 && at(lx, nl) == '\'') {
      *c = '\n';
      newline(lx, nl);
      return nl + 1;
    }
    return -1;
  }
  if (p < lx->length && d != '\\' && d != '\'') {
    *c = d;
    end = p + 1;
  } else if (d == '\\') {
    int e = at(lx, p + 1);
    char tmp[8];
    if (e && strchr("\\'\"ntbr ", e)) {
      *c = char_for_backslash(e);
      end = p + 2;
    } else if (all_of(lx, p + 1, 3, is_digit)) {
      snprintf(tmp, sizeof tmp, "%.3s", lx->text + p + 1);
      if (at(lx, p + 4) == '\'')
        *c = char_for_code(lx, digits_value(lx, p + 1, 3, 10), tmp);
      end = p + 4;
    } else if (e == 'o' && all_of(lx, p + 2, 3, is_octal)) {
      snprintf(tmp, sizeof tmp, "o%.3s", lx->text + p + 2);
      if (at(lx, p + 5) == '\'')
        *c = char_for_code(lx, digits_value(lx, p + 2, 3, 8), tmp);
      end = p + 5;
    } else if (e == 'x' && all_of(lx, p + 2, 2, is_hex)) {
      *c = digits_value(lx, p + 2, 2, 16);
      end = p + 4;
    }
  }
  if (end < 0 || at(lx, end) != '\'') return -1;
  return end + 1;
}

/* \r?\n becomes \n; any further carriage returns are kept. */
static void add_newline(struct buffer *b, struct lexer *lx, long start,
                        long end)
{
  if (end - start > 1) start++;
  buffer_add(b, (const char *) lx->text + start, end - start);
}

static void add_utf8(struct buffer *b, long cp)
{
  char s[4];
  if (cp < 0x80) { s[0] = cp; buffer_add(b, s, 1); }
  else if (cp < 0x800) {
    s[0] = 0xc0 | (cp >> 6); s[1] = 0x80 | (cp & 0x3f);
    buffer_add(b, s, 2);
  } else if (cp < 0x10000) {
    s[0] = 0xe0 | (cp >> 12); s[1] = 0x80 | ((cp >> 6) & 0x3f);
    s[2] = 0x80 | (cp & 0x3f);
    buffer_add(b, s, 3);
  } else {
    s[0] = 0xf0 | (cp >> 18); s[1] = 0x80 | ((cp >> 12) & 0x3f);
    s[2] = 0x80 | ((cp >> 6) & 0x3f); s[3] = 0x80 | (cp & 0x3f);
    buffer_add(b, s, 4);
  }
}

/* Read a "..." string literal; lx->pos is just after the opening quote.
   Returns its contents. */
static struct bytes read_string(struct lexer *lx)
{
  long start = lx->pos - 1;
  struct buffer b = {NULL, 0, 0};
  buffer_add(&b, "", 0);
  for (;;) {
    long pos = lx->pos;
    if (pos >= lx->length)
      error_at(lx, start, "this string literal is not terminated");
    int c = at(lx, pos);
    if (c == '"') {
      lx->pos = pos + 1;
      return (struct bytes) {b.data, b.length};
    }
    if (c == '\\') {
      int e = at(lx, pos + 1);
      char tmp[8];
      long nl = (e == '\r' || e == '\n') ? match_newline(lx, pos + 1) : -1;
      if (nl >= 0) {
        /* \ newline blanks: nothing */
        newline(lx, nl);
        lx->pos = nl;
        while (at(lx, lx->pos) == ' ' || at(lx, lx->pos) == '\t') lx->pos++;
      } else if (e && strchr("\\'\"ntbr ", e)) {
        buffer_add_char(&b, char_for_backslash(e));
        lx->pos = pos + 2;
      } else if (all_of(lx, pos + 1, 3, is_digit)) {
        lx->pos = pos + 4;
        snprintf(tmp, sizeof tmp, "%.3s", lx->text + pos + 1);
        buffer_add_char(&b, char_for_code(lx, digits_value(lx, pos + 1, 3, 10),
                                          tmp));
      } else if (e == 'o' && all_of(lx, pos + 2, 3, is_octal)) {
        lx->pos = pos + 5;
        snprintf(tmp, sizeof tmp, "o%.3s", lx->text + pos + 2);
        buffer_add_char(&b, char_for_code(lx, digits_value(lx, pos + 2, 3, 8),
                                          tmp));
      } else if (e == 'x' && all_of(lx, pos + 2, 2, is_hex)) {
        lx->pos = pos + 4;
        buffer_add_char(&b, digits_value(lx, pos + 2, 2, 16));
      } else if (e == 'u' && at(lx, pos + 2) == '{' && is_hex(at(lx, pos + 3))) {
        long end = pos + 3;
        while (is_hex(at(lx, end))) end++;
        if (at(lx, end) == '}') {
          long n = end - (pos + 3);
          lx->pos = end + 1;
          long cp = n > 6 ? -1 : digits_value(lx, pos + 3, n, 16);
          if (cp < 0 || cp > 0x10ffff || (cp >= 0xd800 && cp <= 0xdfff))
            error_at(lx, pos, "illegal \\u{%.*s} escape", (int) n,
                     lx->text + pos + 3);
          add_utf8(&b, cp);
        } else {
          /* not an escape: a warning, the backslash is kept */
          buffer_add(&b, (const char *) lx->text + pos, 2);
          lx->pos = pos + 2;
        }
      } else {
        /* Illegal escape: a warning, the backslash is kept. */
        buffer_add(&b, (const char *) lx->text + pos,
                   pos + 2 <= lx->length ? 2 : 1);
        lx->pos = pos + 2;
      }
    } else if (c == '\n' || c == '\r') {
      long nl = match_newline(lx, pos);
      if (nl < 0) {
        buffer_add_char(&b, c);
        lx->pos = pos + 1;
      } else {
        add_newline(&b, lx, pos, nl);
        lx->pos = nl;
        newline(lx, nl);
      }
    } else {
      buffer_add_char(&b, c);
      lx->pos = pos + 1;
    }
  }
}

/* The delimiter of a quoted string {delim|...|delim} is lowercase. */
static int valid_delim(const char *delim)
{
  for (; *delim; delim++)
    if (is_upper((unsigned char) *delim)) return 0;
  return 1;
}

static void check_delim(struct lexer *lx, const char *delim)
{
  if (!valid_delim(delim))
    error_at(lx, lx->pos, "%s is not a valid delimiter, it must be "
             "lowercase", delim);
}

/* Read a {delim|...|delim} string; lx->pos is just after the opening '|'.
   Returns its contents. */
static struct bytes read_quoted_string(struct lexer *lx, const char *delim)
{
  long start = lx->pos;
  long close_length = strlen(delim) + 2;
  char *close = xmalloc(close_length + 1);
  sprintf(close, "|%s}", delim);
  long end = start;
  while (end + close_length <= lx->length &&
         memcmp(lx->text + end, close, close_length) != 0)
    end++;
  if (end + close_length > lx->length)
    error_at(lx, start, "this string literal is not terminated");
  struct buffer b = {NULL, 0, 0};
  buffer_add(&b, "", 0);
  long pos = start;
  while (pos < end) {
    long nl = (at(lx, pos) == '\r' || at(lx, pos) == '\n')
      ? match_newline(lx, pos) : -1;
    if (nl >= 0 && nl <= end) {
      add_newline(&b, lx, pos, nl);
      newline(lx, nl);
      pos = nl;
    } else {
      buffer_add_char(&b, at(lx, pos));
      pos++;
    }
  }
  lx->pos = end + close_length;
  return (struct bytes) {b.data, b.length};
}

/* RE_QUOTED_EXT_START: \{(%%?)(EXTATTRIDENT)(\| | BLANK+ DELIM_EXT \|), at
   pos. Sets the kind (QUOTED_STRING_EXPR for {%, ITEM for {%%), the
   extension and the delimiter; returns the end, or -1. */
static long match_quoted_ext_start(struct lexer *lx, long pos,
                                   enum token_kind *kind, char **ext,
                                   char **delim)
{
  if (at(lx, pos) != '{' || at(lx, pos + 1) != '%') return -1;
  long p = pos + 2;
  *kind = TK_QUOTED_STRING_EXPR;
  if (at(lx, p) == '%') { p++; *kind = TK_QUOTED_STRING_ITEM; }
  long ext_end = match_extattrident(lx, p);
  if (ext_end < 0) return -1;
  *ext = copy((const char *) lx->text + p, ext_end - p);
  if (at(lx, ext_end) == '|') {
    *delim = copy("", 0);
    return ext_end + 1;
  }
  long q = ext_end;
  if (!is_blank(at(lx, q))) return -1;
  while (is_blank(at(lx, q))) q++;
  long delim_end = match_delim(lx, q);
  if (at(lx, delim_end) != '|') return -1;
  *delim = copy((const char *) lx->text + q, delim_end - q);
  return delim_end + 1;
}

/* RE_QUOTED_START: \{(DELIM_EXT)\| */
static long match_quoted_start(struct lexer *lx, long pos, char **delim)
{
  if (at(lx, pos) != '{') return -1;
  long end = match_delim(lx, pos + 1);
  if (at(lx, end) != '|') return -1;
  *delim = copy((const char *) lx->text + pos + 1, end - (pos + 1));
  return end + 1;
}

/* RE_COMMENT_QUOTED_START: \{(%%?EXTATTRIDENT BLANK*)?(DELIM_EXT)\| */
static long match_comment_quoted_start(struct lexer *lx, long pos,
                                       char **delim)
{
  if (at(lx, pos) != '{') return -1;
  long p = pos + 1;
  if (at(lx, p) == '%') {
    long q = p + 1;
    if (at(lx, q) == '%') q++;
    long ext_end = match_extattrident(lx, q);
    if (ext_end >= 0) {
      long r = ext_end;
      while (is_blank(at(lx, r))) r++;
      long delim_end = match_delim(lx, r);
      if (at(lx, delim_end) == '|') {
        *delim = copy((const char *) lx->text + r, delim_end - r);
        return delim_end + 1;
      }
    }
  }
  return match_quoted_start(lx, pos, delim);
}

/* -- Comments ---------------------------------------------------------------- */

static int starts_identifier(int c)
{
  return is_identstart(c) || c >= 0xc0;
}

/* Skip a (possibly nested) comment starting at lx->pos. */
static void skip_comment(struct lexer *lx)
{
  long start = lx->pos;
  int depth = 0;
  lx->in_comment = 1;
  for (;;) {
    long pos = lx->pos;
    if (pos >= lx->length) {
      lx->in_comment = 0;
      error_at(lx, start, "this comment is not terminated");
    }
    int c = at(lx, pos);
    char *delim;
    char ch;
    long end;
    if (starts_with(lx, pos, "(*")) {
      depth++;
      lx->pos = pos + 2;
    } else if (starts_with(lx, pos, "*)")) {
      depth--;
      lx->pos = pos + 2;
      if (depth == 0) {
        lx->in_comment = 0;
        return;
      }
    } else if (c == '"') {
      lx->pos = pos + 1;
      read_string(lx);
    } else if (c == '{' && (end = match_comment_quoted_start(lx, pos, &delim))
               >= 0) {
      lx->pos = end;
      if (valid_delim(delim))     /* (otherwise not a string) */
        read_quoted_string(lx, delim);
    } else if (c == '\'') {
      if (starts_with(lx, pos, "''")) lx->pos = pos + 2;
      else {
        end = match_char(lx, pos, &ch);
        lx->pos = end >= 0 ? end : pos + 1;
      }
    } else if (c == '\n' || c == '\r') {
      end = match_newline(lx, pos);
      lx->pos = end >= 0 ? end : pos + 1;
      if (end >= 0) newline(lx, lx->pos);
    } else if (starts_identifier(c)) {
      /* Identifiers may contain quotes: "don't" is one identifier. */
      lx->pos = match_ident(lx, pos);
    } else {
      lx->pos = pos + 1;
    }
  }
}

/* -- Line directives ------------------------------------------------------- */

/* At a '#' at the beginning of a line: a line directive # 42 "file.ml",
   RE_DIRECTIVE: [ \t]*([0-9]+)[ \t]*"([^\n\r"]*)"[^\n\r]*. Returns 1 if
   there is one (and handles it). */
static int try_directive(struct lexer *lx)
{
  long p = lx->pos + 1;
  while (at(lx, p) == ' ' || at(lx, p) == '\t') p++;
  long digits = p;
  while (is_digit(at(lx, p))) p++;
  if (p == digits) return 0;
  long digits_end = p;
  while (at(lx, p) == ' ' || at(lx, p) == '\t') p++;
  if (at(lx, p) != '"') return 0;
  long name = p + 1;
  p = name;
  while (p < lx->length && at(lx, p) != '\n' && at(lx, p) != '\r' &&
         at(lx, p) != '"')
    p++;
  if (at(lx, p) != '"') return 0;
  long name_end = p;
  p++;
  while (p < lx->length && at(lx, p) != '\n' && at(lx, p) != '\r') p++;
  /* The line number: at most max_int (2^62 - 1). */
  const long max_int = 4611686018427387903L;
  long n = 0;
  for (long i = digits; i < digits_end; i++) {
    int d = at(lx, i) - '0';
    if (n > (max_int - d) / 10)
      error_at(lx, lx->pos, "line number out of range in directive");
    n = n * 10 + d;
  }
  lx->pos = p;
  lx->file = copy((const char *) lx->text + name, name_end - name);
  /* The newline ending the directive will increment the line. */
  lx->line = n - 1;
  return 1;
}

/* -- Tokens -------------------------------------------------------------------- */

static struct token lex_token(struct lexer *lx)
{
  long start = lx->pos;
  long line = lx->line;
  long bol = lx->bol;
  int c = at(lx, start);
  long end;

  if (starts_identifier(c)) {
    end = match_letop(lx, start);
    if (end >= 0)
      /* The identifier rule could only match "let"/"and" here, which is
         shorter, so the operator wins. */
      return text_token(lx, c == 'l' ? TK_LETOP : TK_ANDOP, start, end,
                        line, bol);
    end = match_ident(lx, start);
    char *name = copy((const char *) lx->text + start, end - start);
    if (strcmp(name, "_") == 0) {
      lx->pos = end;
      return make_token(lx, TK_UNDERSCORE, start, line, bol);
    }
    if (is_capitalized(name, end - start))
      return text_token(lx, TK_UIDENT, start, end, line, bol);
    int k = keyword(name);
    if (k >= 0) {
      lx->pos = end;
      return make_token(lx, k, start, line, bol);
    }
    k = keyword_operator(name);
    if (k >= 0) return text_token(lx, k, start, end, line, bol);
    return text_token(lx, TK_LIDENT, start, end, line, bol);
  }

  if (c == '\\') {                  /* RE_RAW_IDENT: \#IDENT_EXT */
    end = at(lx, start + 1) == '#' ? match_ident(lx, start + 2) : -1;
    if (end < 0) error_at(lx, lx->pos, "illegal character '\\\\'");
    if (is_capitalized((const char *) lx->text + start + 2,
                       end - start - 2))
      error_at(lx, lx->pos, "%.*s cannot be used as a raw identifier",
               (int) (end - start - 2), lx->text + start + 2);
    struct token t = text_token(lx, TK_LIDENT, start + 2, end, line, bol);
    t.col = start - bol;
    return t;
  }

  if (is_digit(c)) return lex_number(lx, start, line, bol);

  if (c == '"') {
    lx->pos = start + 1;
    struct bytes s = read_string(lx);
    struct token t = make_token(lx, TK_STRING, start, line, bol);
    t.text = s;
    return t;
  }

  if (c == '\'') {
    char ch;
    end = match_char(lx, start, &ch);
    if (end >= 0) {
      lx->pos = end;
      struct token t = make_token(lx, TK_CHAR, start, line, bol);
      t.text.data = copy(&ch, 1);
      t.text.length = 1;
      return t;
    }
    /* RE_BAD_CHAR_ESCAPE: '(\\[^#]) */
    if (at(lx, start + 1) == '\\' && start + 2 < lx->length &&
        at(lx, start + 2) != '#')
      error_at(lx, lx->pos, "illegal backslash escape in string or "
               "character (\\%c)", at(lx, start + 2));
    if (starts_with(lx, start, "''"))
      error_at(lx, lx->pos, "illegal empty character literal ''");
    lx->pos = start + 1;
    return make_token(lx, TK_QUOTE, start, line, bol);
  }

  if (c == '{') {
    enum token_kind kind;
    char *ext, *delim;
    end = match_quoted_ext_start(lx, start, &kind, &ext, &delim);
    if (end >= 0) {
      check_delim(lx, delim);
      lx->pos = end;
      struct bytes s = read_quoted_string(lx, delim);
      struct token t = make_token(lx, kind, start, line, bol);
      t.ext = ext;
      t.text = s;
      t.delim = delim;
      return t;
    }
    end = match_quoted_start(lx, start, &delim);
    if (end >= 0) {
      check_delim(lx, delim);
      lx->pos = end;
      struct bytes s = read_quoted_string(lx, delim);
      struct token t = make_token(lx, TK_STRING, start, line, bol);
      t.text = s;
      t.delim = delim;
      return t;
    }
  }

  return lex_symbol(lx, start, line, bol);
}

/* The next token, skipping blanks and comments. */
static struct token next_token(struct lexer *lx)
{
  for (;;) {
    long pos = lx->pos;
    if (pos >= lx->length)
      return make_token(lx, TK_EOF, pos, lx->line, lx->bol);
    int c = at(lx, pos);
    if (is_blank(c)) {
      while (is_blank(at(lx, lx->pos))) lx->pos++;
    } else if (c == '\n' || c == '\r') {
      long end = match_newline(lx, pos);
      if (end < 0) error_at(lx, lx->pos, "illegal character '\\r'");
      lx->pos = end;
      newline(lx, end);
    } else if (starts_with(lx, pos, "(*")) {
      skip_comment(lx);
    } else if (c == '#' && pos == lx->bol && try_directive(lx)) {
      /* (handled) */
    } else {
      return lex_token(lx);
    }
  }
}

struct token *tokenize(const char *text, size_t length, const char *file,
                       size_t *count)
{
  struct lexer lx = {(const unsigned char *) text, length, file, 0, 1, 0, 0};
  size_t n = 0, size = 1024;
  struct token *tokens = xmalloc(size * sizeof *tokens);
  for (;;) {
    if (n == size) {
      struct token *bigger = xmalloc(2 * size * sizeof *tokens);
      memcpy(bigger, tokens, size * sizeof *tokens);
      tokens = bigger;
      size *= 2;
    }
    tokens[n++] = next_token(&lx);
    if (tokens[n - 1].kind == TK_EOF) {
      *count = n;
      return tokens;
    }
  }
}
