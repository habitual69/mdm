//! Gives mdm-app.exe its icon and version, and puts the bundled engines next to
//! it so that a development build finds them.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=icons");
    // cfg(windows) is about the computer that builds.
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=bin");
        let mut res = winresource::WindowsResource::new();
        res.set_icon("icons/icon.ico");
        res.set("ProductName", "mDm Media Download Manager");
        res.set("FileDescription", "mDm Media Download Manager");
        // Per-monitor scaling, and the current look of the message boxes.
        res.set_manifest(include_str!("app.manifest"));
        res.compile().expect("cannot embed the icon and version");
        copy_engines();
    }
}

#[cfg(windows)]
fn copy_engines() {
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("set by cargo"));
    // OUT_DIR is <profile>/build/…/out; what is between differs by cargo version.
    let build = out.ancestors().find(|dir| dir.file_name().is_some_and(|name| name == "build"));
    let Some(profile) = build.and_then(|dir| dir.parent()) else { return };
    let Ok(engines) = std::fs::read_dir("bin") else { return };
    let target = profile.join("bin");
    let _ = std::fs::create_dir_all(&target);
    for file in engines.flatten() {
        let copy = target.join(file.file_name());
        // One that mDm has updated itself stays.
        let age = |path: &std::path::Path| path.metadata().and_then(|m| m.modified()).ok();
        if age(&copy).is_none_or(|old| age(&file.path()).is_some_and(|new| new > old)) {
            let _ = std::fs::copy(file.path(), copy);
        }
    }
}
