/// Embedded files are read when the crate is compiled. Cargo notices edits by itself, but not a new file.
fn main() {
    println!("cargo::rerun-if-changed=templates");
    println!("cargo::rerun-if-changed=static");
}
