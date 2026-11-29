let p s = print_string s; print_newline ()
let describe n = match n with
  | 0 -> "zero"
  | 1 | 2 | 3 -> "small"
  | n when n < 0 -> "negative"
  | _ -> "large"
let () = p (describe 0); p (describe 2); p (describe (-5)); p (describe 100)
let classify c = match c with
  | 'a' | 'e' | 'i' | 'o' | 'u' -> "vowel"
  | 'a'..'z' -> "consonant"
  | '0'..'9' -> "digit"
  | _ -> "other"
let () = p (classify 'e'); p (classify 'x'); p (classify '7'); p (classify '!')
let greet = function "hello" -> "world" | "" -> "empty" | s -> s ^ "?"
let () = p (greet "hello"); p (greet ""); p (greet "abc")
let opt = function None -> "none" | Some 0 -> "some zero" | Some _ -> "some"
let () = p (opt None); p (opt (Some 0)); p (opt (Some 3))
let f = function
  | (0, 0) -> "origin"
  | (0, _) | (_, 0) -> "axis"
  | (x, y) when x = y -> "diagonal"
  | _ -> "plane"
let () = p (f (0, 0)); p (f (0, 5)); p (f (3, 0)); p (f (2, 2)); p (f (1, 2))
let g = function
  | [] -> "empty"
  | [_] -> "one"
  | [x; y] as l when x = y -> "pair of equal" ^ (if l = [x; x] then "!" else "?")
  | _ :: _ :: _ -> "many"
let () = p (g []); p (g [1]); p (g [1; 1]); p (g [1; 2]); p (g [1; 2; 3])
let h = function (Some x, _) | (None, x) -> x
let () = print_int (h (Some 1, 2) + h (None, 10)); print_newline ()
let k = function -1 -> "minus one" | 1 -> "one" | _ -> "other"
let () = p (k (-1)); p (k 1); p (k 0)
let fl = function 0.5 -> "half" | -1.5 -> "neg" | _ -> "other"
let () = p (fl 0.5); p (fl (-1.5)); p (fl 2.)
let b = function true -> "yes" | false -> "no"
let () = p (b true); p (b false)
let u () = match () with () -> "unit"
let () = p (u ())
let nested x = match x with
  | Some (Some (a, b)) -> a + b
  | Some None -> -1
  | None -> 0
let () = print_int (nested (Some (Some (1, 2)))); print_int (nested (Some None)); print_int (nested None); print_newline ()
let alias = function (1 | 2) as n -> n * 10 | n -> n
let () = print_int (alias 1 + alias 2 + alias 3); print_newline ()
let x = match 1 with 1 -> match 2 with 2 -> "inner" | _ -> "x" | _ -> "outer"
let () = p x
let y = match 5 with n -> let m = n * 2 in if m > 5 then "big" else "small"
let () = p y
let z = (match 1 with 1 -> "a" | _ -> "b") ^ "c"
let () = p z
let sum3 = function a :: b :: c :: _ -> a + b + c | _ -> 0
let () = print_int (sum3 [1; 2; 3; 4]); print_newline ()
let first_char s = match s with "" -> 'X' | _ -> 'Y'
let () = print_char (first_char ""); print_newline ()
