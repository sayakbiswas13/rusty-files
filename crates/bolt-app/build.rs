//! Embeds the application icon and version details into the executable.
//! GPUI loads icon resource 1 for its windows; the tray uses the same one.

fn main() {
    println!("cargo:rerun-if-changed=assets/rusty-files.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon_with_id("assets/rusty-files.ico", "1");
        res.set("ProductName", "Rusty Files");
        res.set("FileDescription", "Rusty Files");
        res.compile()
            .expect("embed the icon resource (needs rc.exe from the Windows SDK)");
    }
}
