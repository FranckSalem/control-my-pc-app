fn main() {
    slint_build::compile_with_config(
        "ui/panel.slint",
        slint_build::CompilerConfiguration::new().with_style("fluent-dark".into()),
    )
    .unwrap();
    #[cfg(windows)]
    embed_resource::compile("res/app.rc", embed_resource::NONE).manifest_required().unwrap();
}
