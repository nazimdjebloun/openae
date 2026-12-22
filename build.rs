//! Puts openAE's icon and name into the Windows program (`brand/openae.rc`).

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=brand/openae.rc");
    println!("cargo::rerun-if-changed=brand/openae.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let part = |name: &str| std::env::var(name).unwrap_or_else(|_| "0".to_owned());
    let (major, minor, patch) = (
        part("CARGO_PKG_VERSION_MAJOR"),
        part("CARGO_PKG_VERSION_MINOR"),
        part("CARGO_PKG_VERSION_PATCH"),
    );
    let macros = [
        format!("OPENAE_VERSION_COMMAS={major},{minor},{patch},0"),
        format!("OPENAE_VERSION=\"{major}.{minor}.{patch}\""),
    ];
    // Without a resource compiler openAE still builds, just with no icon.
    if let Err(error) = embed_resource::compile("brand/openae.rc", &macros).manifest_required() {
        println!("cargo::warning=openae.exe gets no icon: {error}");
    }
}
