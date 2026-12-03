//! Prints the names of the primitives that the interpreter has, one per line.

fn main() {
    for name in interpreter::runtime::primitive_names() {
        println!("{name}");
    }
}
