fn main() {
    #[cfg(target_os = "windows")]
    {
        println!("cargo:rerun-if-changed=packaging/icons/soundcumulus.ico");
        println!("cargo:rerun-if-changed=packaging/icons/soundcumulus.rc");
        embed_resource::compile(
            "packaging/icons/soundcumulus.rc",
            embed_resource::ParamsIncludeDirs(["."]),
        )
        .manifest_required()
        .expect("Failed to embed Windows application icon");
    }
}
