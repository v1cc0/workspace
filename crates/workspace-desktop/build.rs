fn main() {
    println!("cargo::rerun-if-changed=assets/workspace.rc");
    println!("cargo::rerun-if-changed=assets/workspace.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    embed_resource::compile_for(
        "assets/workspace.rc",
        ["workspace"],
        embed_resource::ParamsIncludeDirs(["assets"]),
    )
    .manifest_required()
    .expect("could not embed the Workspace application icon");
}
