fn main() {
    println!("cargo:rustc-env=BUILD_INFO_STAMP=unknown");
    println!("cargo:rustc-env=BUILD_INFO_DIRTY=");
}
