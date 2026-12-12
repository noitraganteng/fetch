fn main() {
    let config = slint_build::CompilerConfiguration::new().with_style("fluent-dark".into());
    slint_build::compile_with_config("ui/app.slint", config).expect("Slint UI failed to compile");

    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico")
            .set("ProductName", "Fetch")
            .set("FileDescription", "Fetch")
            .set("LegalCopyright", "Fetch. Bundles third-party tools under their own licenses; see THIRD_PARTY_NOTICES.");
        res.compile().expect("Could not embed the Windows icon and version info");
    }
}
