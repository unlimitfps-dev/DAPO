
// Copyright (c) 2026 Your Name / Organization.
// Licensed under the Custom Source-Available Software License, Version 1.0.
// See the LICENSE file in the project root for full terms.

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
