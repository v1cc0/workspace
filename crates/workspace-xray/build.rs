fn main() {
    println!("cargo::rerun-if-changed=assets/workspace-cloud.rc");
    println!("cargo::rerun-if-changed=assets/workspace-cloud.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    embed_resource::compile_for(
        "assets/workspace-cloud.rc",
        ["workspace-cloud"],
        embed_resource::ParamsIncludeDirs(["assets"]),
    )
    .manifest_required()
    .expect("could not embed the Workspace Cloud icon");
}
