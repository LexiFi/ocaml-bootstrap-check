//! Prints the names of the primitives that rustrun has, one per line.

fn main() {
    for name in rustrun::runtime::primitive_names() {
        println!("{name}");
    }
}
