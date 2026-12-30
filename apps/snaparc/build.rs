fn main() {
    println!("cargo:rerun-if-changed=resources/snaparc.rc");
    println!("cargo:rerun-if-changed=../../assets/icon/snaparc.ico");

    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "windows" {
        // Embed application icon and VERSIONINFO only; GPUI already embeds the
        // Windows 10 PerMonitorV2 / SegmentHeap manifest (`gpui.manifest.xml`).
        let _ = embed_resource::compile("resources/snaparc.rc", embed_resource::NONE);
    }
}
