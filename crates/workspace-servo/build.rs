fn main() {
    println!("cargo::rerun-if-changed=assets/workspace-web.rc");
    println!("cargo::rerun-if-changed=assets/workspace-web.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    embed_resource::compile_for(
        "assets/workspace-web.rc",
        ["workspace-web"],
        embed_resource::ParamsIncludeDirs(["assets"]),
    )
    .manifest_required()
    .expect("could not embed the Workspace Web icon");
}
