// Copyright (C) 2026 Dan1el0sky
// SPDX-License-Identifier: GPL-3.0-only

//! Gives the programs their icon and version details.

fn main() {
    println!("cargo:rerun-if-changed=assets/nodoff.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    winresource::WindowsResource::new()
        .set_icon("assets/nodoff.ico")
        .set("ProductName", "Nodoff")
        .set("FileDescription", "Nodoff")
        .set("LegalCopyright", "Copyright (C) 2026 Dan1el0sky. GPL-3.0.")
        .compile()
        .expect("could not add the icon (is the Windows SDK installed?)");
}
