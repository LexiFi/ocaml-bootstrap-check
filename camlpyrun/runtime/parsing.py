"""runtime/parsing.c: the pushdown automaton of ocamlyacc-generated parsers
(caml_parse_engine). A direct port."""

from ..prims import primitive
from .lexing import shorts

# Fields of Parsing.parse_tables
(ACTIONS, TRANSL_CONST, TRANSL_BLOCK, LHS, LEN, DEFRED, DGOTO, SINDEX, RINDEX,
 GINDEX, TABLESIZE, TABLE, CHECK, ERROR_FUNCTION, NAMES_CONST,
 NAMES_BLOCK) = range(16)
# Fields of Parsing.parser_env
(S_STACK, V_STACK, SYMB_START_STACK, SYMB_END_STACK, STACKSIZE, STACKBASE,
 CURR_CHAR, LVAL, SYMB_START, SYMB_END, ASP, RULE_LEN, RULE_NUMBER, SP,
 STATE, ERRFLAG) = range(16)
# Parsing.parser_input
(START, TOKEN_READ, STACKS_GROWN_1, STACKS_GROWN_2, SEMANTIC_ACTION_COMPUTED,
 ERROR_DETECTED) = range(6)
# Parsing.parser_output
(READ_TOKEN, RAISE_PARSE_ERROR, GROW_STACKS_1, GROW_STACKS_2,
 COMPUTE_SEMANTIC_ACTION, CALL_ERROR_FUNCTION) = range(6)
ERRCODE = 256


@primitive
def caml_parse_engine(tables, env, cmd, arg):
    """The pushdown automaton. The C code is a state machine using gotos;
    here `label` says where to continue."""
    t = tables.fields
    e = env.fields
    defred, sindex, rindex, gindex = (shorts(t[DEFRED]), shorts(t[SINDEX]),
                                      shorts(t[RINDEX]), shorts(t[GINDEX]))
    check, table, lens, lhs = (shorts(t[CHECK]), shorts(t[TABLE]),
                               shorts(t[LEN]), shorts(t[LHS]))
    dgoto = shorts(t[DGOTO])
    tablesize = t[TABLESIZE]

    def save():
        e[SP], e[STATE], e[ERRFLAG] = sp, state, errflag

    if cmd == START:
        state, sp, errflag = 0, e[SP], 0
        label = "loop"
    else:
        sp, state, errflag = e[SP], e[STATE], e[ERRFLAG]
        label = {TOKEN_READ: "token_read", ERROR_DETECTED: "recover",
                 STACKS_GROWN_1: "push", STACKS_GROWN_2: "semantic_action",
                 SEMANTIC_ACTION_COMPUTED: "action_computed"}[cmd]
    while True:
        if label == "loop":
            n = defred[state]
            if n != 0:
                label = "reduce"
                continue
            if e[CURR_CHAR] >= 0:
                label = "testshift"
                continue
            save()
            return READ_TOKEN
        if label == "token_read":
            if type(arg) is int:
                e[CURR_CHAR] = t[TRANSL_CONST].fields[arg]
                e[LVAL] = 0
            else:
                e[CURR_CHAR] = t[TRANSL_BLOCK].fields[arg.tag]
                e[LVAL] = arg.fields[0]
            label = "testshift"
        elif label == "testshift":
            cc = e[CURR_CHAR]
            n1 = sindex[state]
            n2 = n1 + cc
            if n1 != 0 and 0 <= n2 <= tablesize and check[n2] == cc:
                label = "shift"
                continue
            n1 = rindex[state]
            n2 = n1 + cc
            if n1 != 0 and 0 <= n2 <= tablesize and check[n2] == cc:
                n = table[n2]
                label = "reduce"
                continue
            if errflag > 0:
                label = "recover"
                continue
            save()
            return CALL_ERROR_FUNCTION
        elif label == "recover":
            if errflag < 3:
                errflag = 3
                while True:
                    state1 = e[S_STACK].fields[sp]
                    n1 = sindex[state1]
                    n2 = n1 + ERRCODE
                    if n1 != 0 and 0 <= n2 <= tablesize and \
                            check[n2] == ERRCODE:
                        label = "shift_recover"
                        break
                    if sp <= e[STACKBASE]:
                        return RAISE_PARSE_ERROR
                    sp -= 1
            else:
                if e[CURR_CHAR] == 0:
                    return RAISE_PARSE_ERROR
                e[CURR_CHAR] = -1
                label = "loop"
        elif label == "shift":
            e[CURR_CHAR] = -1
            if errflag > 0:
                errflag -= 1
            label = "shift_recover"
        elif label == "shift_recover":
            state = table[n2]
            sp += 1
            if sp < e[STACKSIZE]:
                label = "push"
                continue
            save()
            return GROW_STACKS_1
        elif label == "push":
            e[S_STACK].fields[sp] = state
            e[V_STACK].fields[sp] = e[LVAL]
            e[SYMB_START_STACK].fields[sp] = e[SYMB_START]
            e[SYMB_END_STACK].fields[sp] = e[SYMB_END]
            label = "loop"
        elif label == "reduce":
            m = lens[n]
            e[ASP] = sp
            e[RULE_NUMBER] = n
            e[RULE_LEN] = m
            sp = sp - m + 1
            m = lhs[n]
            state1 = e[S_STACK].fields[sp - 1]
            n1 = gindex[m]
            n2 = n1 + state1
            if n1 != 0 and 0 <= n2 <= tablesize and check[n2] == state1:
                state = table[n2]
            else:
                state = dgoto[m]
            if sp < e[STACKSIZE]:
                label = "semantic_action"
                continue
            save()
            return GROW_STACKS_2
        elif label == "semantic_action":
            save()
            return COMPUTE_SEMANTIC_ACTION
        elif label == "action_computed":
            e[S_STACK].fields[sp] = state
            e[V_STACK].fields[sp] = arg
            asp = e[ASP]
            e[SYMB_END_STACK].fields[sp] = e[SYMB_END_STACK].fields[asp]
            if sp > asp:
                # an epsilon production: symb_start is symb_end
                e[SYMB_START_STACK].fields[sp] = \
                    e[SYMB_END_STACK].fields[asp]
            label = "loop"


@primitive
def caml_set_parser_trace(flag):
    return 0
