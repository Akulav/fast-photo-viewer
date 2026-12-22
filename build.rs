// The icon, the version info and the manifest inside the .exe.
fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=assets/app.manifest");
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/icon.ico")
        .set_manifest_file("assets/app.manifest")
        .set("ProductName", "Fast Photo Viewer")
        .set("FileDescription", "Fast Photo Viewer") // the name in "Open with"
        .set("CompanyName", "Akulav")
        .set("LegalCopyright", "Made by Akulav");
    res.compile().expect("could not embed the icon and manifest");
}
