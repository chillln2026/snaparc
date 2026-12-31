fn main() {
    println!("cargo:rerun-if-changed=resources/snaparc.rc");
    println!("cargo:rerun-if-changed=resources/snaparc.manifest");
    println!("cargo:rerun-if-changed=../../assets/icon/snaparc.ico");

    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "windows" {
        let manifest_dir = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
        let out_dir = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
        let icon_src = manifest_dir.join("../../assets/icon/snaparc.ico");
        let icon_dst = out_dir.join("snaparc.ico");
        std::fs::copy(&icon_src, &icon_dst).expect("failed to copy snaparc.ico into OUT_DIR");

        // Embed application icon, PerMonitorV2/SegmentHeap manifest, and VERSIONINFO.
        embed_resource::compile(
            "resources/snaparc.rc",
            embed_resource::ParamsIncludeDirs([&out_dir]),
        )
        .manifest_required()
        .expect("failed to compile Windows icon/manifest/version resources");
    }
}
