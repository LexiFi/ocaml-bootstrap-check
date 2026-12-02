# byterun: linked with OCaml's runtime, built in ../ocaml (configure, then
# `make runtime/libcamlrun.a runtime/prims.o`).

OCAML = ../ocaml
CC = cc
CFLAGS = -O2 -g -Wall -std=gnu11 -fno-strict-aliasing -fwrapv -pthread \
  -I$(OCAML)/runtime
LIBS = $(OCAML)/runtime/prims.o $(OCAML)/runtime/libcamlrun.a -lm -lpthread

EVALUATOR = main.o server.o driver.o deps.o modules.o compile.o translprim.o \
  disambiguate.o env.o values.o runtime.o parser.o ast.o lexer.o util.o

all: byterun step1 lexdump astdump

byterun: $(EVALUATOR)
	$(CC) $(CFLAGS) -Wl,-E -o $@ $(EVALUATOR) $(LIBS)

step1: step1.o runtime.o
	$(CC) $(CFLAGS) -Wl,-E -o $@ step1.o runtime.o $(LIBS)

lexdump: lexdump.o lexer.o util.o
	$(CC) $(CFLAGS) -o $@ lexdump.o lexer.o util.o

astdump: astdump.o parser.o ast.o lexer.o util.o
	$(CC) $(CFLAGS) -o $@ astdump.o parser.o ast.o lexer.o util.o

HEADERS = $(wildcard *.h)

%.o: %.c $(HEADERS)
	$(CC) $(CFLAGS) -c $<

clean:
	rm -f *.o byterun step1 lexdump astdump

.PHONY: all clean
