/* The OCaml lexer: a translation of camlpyrun/lexer.py (which follows the
   token rules of parsing/lexer.mll). Same token kinds, same values, same
   positions; tools/compare_lexer.py --dump and byterun's lexdump print the
   tokens of a file in the same format, to compare the two.

   Memory is never freed (see README.md): tokens and their strings live as
   long as the process. A lexical error prints a message and exits. */

#ifndef BYTERUN_LEXER_H
#define BYTERUN_LEXER_H

#include <stddef.h>

/* The kinds of tokens, named as in parsing/parser.mly. TOKEN_KINDS is a
   list (an "X macro"): it makes the enum below, TK_EOF..., and the table
   of their names, token_kind_name, from a single list. */
#define TOKEN_KINDS(X) \
  X(EOF) X(LIDENT) X(UIDENT) X(INT) X(FLOAT) X(CHAR) X(STRING) \
  X(QUOTED_STRING_EXPR) X(QUOTED_STRING_ITEM) X(LABEL) X(OPTLABEL) \
  X(UNDERSCORE) X(QUOTE) X(LETOP) X(ANDOP) X(DOTOP) X(PREFIXOP) X(HASHOP) \
  X(INFIXOP0) X(INFIXOP1) X(INFIXOP2) X(INFIXOP3) X(INFIXOP4) \
  /* keywords */ \
  X(AND) X(AS) X(ASSERT) X(BEGIN) X(CLASS) X(CONSTRAINT) X(DO) X(DONE) \
  X(DOWNTO) X(EFFECT) X(ELSE) X(END) X(EXCEPTION) X(EXTERNAL) X(FALSE) \
  X(FOR) X(FUN) X(FUNCTION) X(FUNCTOR) X(IF) X(IN) X(INCLUDE) X(INHERIT) \
  X(INITIALIZER) X(LAZY) X(LET) X(MATCH) X(METHOD) X(MODULE) X(MUTABLE) \
  X(NEW) X(NONREC) X(OBJECT) X(OF) X(OPEN) X(OR) X(PRIVATE) X(REC) X(SIG) \
  X(STRUCT) X(THEN) X(TO) X(TRUE) X(TRY) X(TYPE) X(VAL) X(VIRTUAL) \
  X(WHEN) X(WHILE) X(WITH) \
  /* fixed symbols */ \
  X(AMPERSAND) X(AMPERAMPER) X(BACKQUOTE) X(LPAREN) X(RPAREN) X(STAR) \
  X(COMMA) X(MINUSGREATER) X(DOT) X(DOTDOT) X(COLON) X(COLONCOLON) \
  X(COLONEQUAL) X(COLONGREATER) X(SEMI) X(SEMISEMI) X(LESS) X(LESSMINUS) \
  X(EQUAL) X(LBRACKET) X(LBRACKETBAR) X(LBRACKETLESS) X(LBRACKETGREATER) \
  X(RBRACKET) X(LBRACE) X(LBRACELESS) X(BAR) X(BARBAR) X(BARRBRACKET) \
  X(GREATER) X(GREATERRBRACKET) X(RBRACE) X(GREATERRBRACE) X(LBRACKETAT) \
  X(LBRACKETATAT) X(LBRACKETATATAT) X(LBRACKETPERCENT) \
  X(LBRACKETPERCENTPERCENT) X(BANG) X(PLUS) X(PLUSDOT) X(PLUSEQ) X(MINUS) \
  X(MINUSDOT) X(PERCENT) X(TILDE) X(QUESTION) X(HASH)

#define TOKEN_ENUM(name) TK_##name,
enum token_kind { TOKEN_KINDS(TOKEN_ENUM) };
#undef TOKEN_ENUM

extern const char *token_kind_name[];

/* A string of bytes, which may contain '\0' (string literals). */
struct bytes {
  const char *data;
  size_t length;
};

/* A token. Its value depends on its kind:

     LIDENT, UIDENT, LABEL, OPTLABEL, LETOP...,
     operators (INFIXOP0...)         text: the name
     INT, FLOAT                      text: the literal, modifier: a
                                     character or 0
     CHAR                            text: the character (one byte)
     STRING                          text: the contents, delim: NULL for
                                     "...", the delimiter for {id|...|id}
     QUOTED_STRING_EXPR, _ITEM       ext: the extension, text: the
                                     contents, delim: the delimiter
     anything else                   text.data is NULL

   `file` is the file of the position: the one given, or that of a line
   directive (# 42 "file.ml"). */
struct token {
  enum token_kind kind;
  struct bytes text;
  char modifier;
  const char *delim;
  const char *ext;
  const char *file;
  long line;
  int col;
  int end_col;          /* the column after the token (on its first line) */
};

/* The tokens of `text` (`length` bytes), ending with EOF; their number in
   *count. `file` is the name used in locations. */
struct token *tokenize(const char *text, size_t length, const char *file,
                       size_t *count);

#endif
