fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    let mut r = winresource::WindowsResource::new();
    r.set_icon("assets/icon.ico").set("ProductName", "Northbook").set("FileDescription", "Northbook").set("LegalCopyright", "");
    r.compile().expect("the Windows SDK resource compiler");
}
