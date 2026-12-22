fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");

    if std::env::var("CARGO_CFG_TARGET_OS").map_or(true, |os| os != "windows") {
        return;
    }

    let mut resource = winres::WindowsResource::new();
    resource
        .set_icon("assets/icon.ico")
        .set("FileDescription", "dapo")
        .set("ProductName", "dapo")
        .set("OriginalFilename", "dapo.exe");
    resource
        .compile()
        .expect("could not embed assets/icon.ico into the Windows executable");
}
