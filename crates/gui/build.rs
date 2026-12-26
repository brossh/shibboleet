//! Lists the translations, and embeds the icon and the application manifest into the Windows executable.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    translations();
    libraries();
    // The main thread runs large async command frames; Windows gives it 1 MB, Linux 8 MB.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/STACK:16777216");
    }
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=windows");
        println!("cargo:rerun-if-changed=../../assets/brossh.ico");
        let part = |name: &str| std::env::var(format!("CARGO_PKG_VERSION_{name}")).unwrap();
        let version = [
            format!("VERSION_NUMBERS={},{},{},0", part("MAJOR"), part("MINOR"), part("PATCH")),
            format!("VERSION_TEXT=\"{}\"", env!("CARGO_PKG_VERSION")),
        ];
        embed_resource::compile("windows/brossh.rc", &version).manifest_required().expect("resources");
    }
}

/// `BROSSH_LIBRARIES` holds the paths of the DLLs that are shipped with the program. Their
/// hashes go into it, and it does not load them before it has checked them; everything else
/// that it needs comes from the folder of Windows, never from the one it lies in.
fn libraries() {
    use sha2::Digest;
    println!("cargo:rerun-if-env-changed=BROSSH_LIBRARIES");
    let given = std::env::var_os("BROSSH_LIBRARIES").unwrap_or_default();
    let list: Vec<_> = std::env::split_paths(&given).filter(|path| !path.as_os_str().is_empty()).map(|path| {
        println!("cargo:rerun-if-changed={}", path.display());
        let bytes = std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        println!("cargo:rustc-link-arg-bin=shibboleet=/DELAYLOAD:{name}");
        format!("({name:?}, {:?})", <[u8; 32]>::from(sha2::Sha256::digest(&bytes)))
    }).collect();
    if !list.is_empty() {
        println!("cargo:rustc-link-arg-bin=shibboleet=/DEPENDENTLOADFLAG:0x800");
        println!("cargo:rustc-link-arg-bin=shibboleet=/IGNORE:4199");
        println!("cargo:rustc-link-arg-bin=shibboleet=delayimp.lib");
    }
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    std::fs::write(out.join("libraries.rs"), format!("&[{}]", list.join(", "))).expect("libraries.rs");
}

/// Every `translations/<code>.po` is a language of the program. It is compiled as `msgfmt` does.
fn translations() {
    println!("cargo:rerun-if-changed=translations");
    let folder = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("translations");
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let mut files: Vec<_> = std::fs::read_dir(folder).expect("translations").flatten().map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == "po")).collect();
    files.sort();
    let list: Vec<_> = files.iter().map(|path| {
        println!("cargo:rerun-if-changed={}", path.display());
        let code = path.file_stem().unwrap().to_str().unwrap();
        let po = polib::po_file::parse(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        let compiled = out.join(code).with_extension("mo");
        polib::mo_file::write(&po, &compiled).expect("mo");
        // The reader of the `tr` library finds the plural rule only right after the semicolon.
        let mut mo = std::fs::read(&compiled).expect("mo");
        let rule = mo.windows(9).position(|part| part == b"; plural=").unwrap_or_else(|| panic!("{code}: no plural rule"));
        mo[rule..rule + 2].copy_from_slice(b" ;");
        std::fs::write(&compiled, mo).expect("mo");
        format!("({code:?}, {:?}, include_bytes!({compiled:?}))", po.metadata.language_team)
    }).collect();
    std::fs::write(out.join("translations.rs"), format!("&[{}]", list.join(", "))).expect("translations.rs");
}
