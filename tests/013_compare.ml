let pb b = print_string (if b then "T" else "F")
let pi n = print_int n; print_string " "
let () = pb ((1, 2) = (1, 2)); pb ((1, 2) < (1, 3)); pb ((2, 0) > (1, 9)); print_newline ()
let () = pb ([1; 2] = [1; 2]); pb ([1; 2] < [1; 3]); pb ([1] < [1; 2]); pb ([] < [1]); print_newline ()
let () = pb (Some 1 > None); pb (Some 1 < Some 2); pb (None = None); print_newline ()
let () = pi (compare [1; 2] [1; 2]); pi (compare [2] [1; 5]); pi (compare (Some 3) None); print_newline ()
let () = pi (compare ("a", 1) ("a", 2)); pi (compare ("b", 1) ("a", 2)); print_newline ()
let () = pb ((1., 2.) = (1., 2.)); pb ((nan, 1.) = (nan, 1.)); pb ([nan] < [1.]); print_newline ()
let () = pi (compare (nan, 1.) (nan, 1.)); pi (compare [nan] [0.]); print_newline ()
let () = let l = [1; 2] in pb (l == l); pb (l != [1; 2]); print_newline ()
let rec range a b = if a > b then [] else a :: range (a + 1) b
let rec rev_range acc a b = if a > b then acc else rev_range (a :: acc) (a + 1) b
let big1 = rev_range [] 1 100_000 and big2 = rev_range [] 1 100_000
let () = pb (big1 = big2); pb (big1 < 0 :: big2); print_newline ()
let () = pb (max_int > 0); pb (min_int < 0); print_newline ()
