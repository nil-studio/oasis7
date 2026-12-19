#[cfg(target_arch = "wasm32")]
fn main() {
    eprintln!("offline viewer codec comparison requires a native build");
    std::process::exit(64);
}

#[cfg(not(target_arch = "wasm32"))]
mod native;

#[cfg(not(target_arch = "wasm32"))]
fn main() {
    native::run();
}
