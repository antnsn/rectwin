//! Embeds the icon, version info and application manifest in rectwin.exe.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/rectwin.ico");
    println!("cargo:rerun-if-changed=assets/rectwin.manifest");

    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/rectwin.ico");
    res.set_manifest_file("assets/rectwin.manifest");
    res.set("ProductName", "rectwin");
    res.set("FileDescription", "rectwin");
    res.set(
        "LegalCopyright",
        "Apache-2.0. Port of RectangleWin, (c) 2022 Ahmet Alp Balkan",
    );
    res.compile().expect("compile Windows resources");
}
