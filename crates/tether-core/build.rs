fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        #[cfg(target_os = "macos")]
        {
            println!("cargo:rerun-if-changed=src/adapters/reminders_ek.m");
            println!("cargo:rerun-if-changed=src/handoff/notifications_un.m");
            cc::Build::new()
                .file("src/adapters/reminders_ek.m")
                .file("src/handoff/notifications_un.m")
                .flag("-fobjc-arc")
                .flag("-Wno-deprecated-declarations")
                .compile("tether_reminders_ek");
            println!("cargo:rustc-link-lib=framework=EventKit");
            println!("cargo:rustc-link-lib=framework=UserNotifications");
            println!("cargo:rustc-link-lib=framework=Foundation");
            println!("cargo:rustc-link-lib=framework=CoreGraphics");
            println!("cargo:rustc-link-lib=framework=ApplicationServices");
        }
    }
}
