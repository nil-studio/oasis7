// Allocation qualification belongs to the control and effects readers.
// This entry is still registered in the reviewed build-script inventory.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
}
