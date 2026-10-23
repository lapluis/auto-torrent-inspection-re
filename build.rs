fn main() {
    println!("cargo:rerun-if-changed=ati.manifest");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        // Select Common Controls v6 before import resolution. Runtime activation is
        // too late when release LTO turns NWG's subclass helpers into named imports.
        println!("cargo:rustc-link-arg-bin=ati=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bin=ati=/MANIFESTINPUT:ati.manifest");
    }
}
