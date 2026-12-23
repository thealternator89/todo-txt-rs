fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/todo-txt.rc");
    println!("cargo:rerun-if-changed=assets/icon.ico");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let assets_dir = std::path::Path::new("assets");
        embed_resource::compile(
            assets_dir.join("todo-txt.rc"),
            embed_resource::ParamsIncludeDirs([assets_dir]),
        )
        .manifest_required()
        .expect("failed to compile Windows icon resource (assets/todo-txt.rc)");
    }
}
