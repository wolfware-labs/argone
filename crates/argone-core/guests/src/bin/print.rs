//! Write 100,000 bytes in numbered lines.

fn main() {
    for number in 0..10_000 {
        println!("{number:09}");
    }
}
