fn main() {
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=../../packaging/windows/app.rc");
        println!("cargo:rerun-if-changed=../../packaging/windows/rustsync.ico");
        embed_resource::compile("../../packaging/windows/app.rc", embed_resource::NONE)
            .manifest_required()
            .expect("embed the Windows app resources");
    }
}
