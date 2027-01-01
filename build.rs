fn main() {
    // GPUI imports TaskDialogIndirect. Embed the Common Controls v6 dependency
    // directly in the executable, along with the app icon and DPI policy.
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=windows/AirArco.manifest");
        println!("cargo:rerun-if-changed=windows/AirArco.ico");
        println!("cargo:rerun-if-changed=windows/AirArco.rc");
        embed_resource::compile("windows/AirArco.rc", embed_resource::NONE)
            .manifest_required()
            .expect("AirArco needs Common Controls v6");
    }
}
