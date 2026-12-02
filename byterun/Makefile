# byterun: linked with OCaml's runtime, built in ../ocaml (configure, then
# `make runtime/libcamlrun.a runtime/prims.o`).

OCAML = ../ocaml
CC = cc
CFLAGS = -O2 -g -Wall -std=gnu11 -fno-strict-aliasing -fwrapv -pthread \
  -I$(OCAML)/runtime
LIBS = $(OCAML)/runtime/prims.o $(OCAML)/runtime/libcamlrun.a -lm -lpthread

step1: step1.o runtime.o
	$(CC) $(CFLAGS) -Wl,-E -o $@ step1.o runtime.o $(LIBS)

%.o: %.c runtime.h
	$(CC) $(CFLAGS) -c $<

clean:
	rm -f *.o step1

.PHONY: clean
