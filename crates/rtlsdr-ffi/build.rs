// Link the system librtlsdr. RTLSDR_LIB_DIR overrides the search path
// (static builds point it at a directory holding librtlsdr.a).
fn main() {
    println!("cargo:rerun-if-env-changed=RTLSDR_LIB_DIR");
    println!("cargo:rerun-if-env-changed=RTLSDR_STATIC");
    if let Ok(dir) = std::env::var("RTLSDR_LIB_DIR") {
        println!("cargo:rustc-link-search=native={dir}");
    }
    if std::env::var("RTLSDR_STATIC").is_ok() {
        println!("cargo:rustc-link-lib=static=rtlsdr");
        println!("cargo:rustc-link-lib=usb-1.0");
    } else {
        println!("cargo:rustc-link-lib=rtlsdr");
    }
}
