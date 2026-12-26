//! Gives the Windows program its icon, and the name Windows shows for it.

fn main() {
    let icon = "../../assets/hatoplayarr.ico";
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed={icon}");
    // The system it's built for, which may not be the one it's built on.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    winresource::WindowsResource::new()
        .set_icon(icon)
        .set("ProductName", "HatoPlayarr")
        .set("FileDescription", "HatoPlayarr")
        .compile()
        .expect("the Windows icon and name");
}
