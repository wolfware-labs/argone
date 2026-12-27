//! Require file imports even when the file does not exist.

fn main() {
    let _ = std::fs::read("example.txt");
}
