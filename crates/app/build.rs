//! The commit that this program is built from, for reports and "Diagnostics", and its icon and version metadata on
//! Windows.

use std::{path::PathBuf, process::Command};

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok().filter(|out| out.status.success())?;
    Some(String::from_utf8(out.stdout).ok()?.trim().to_owned()).filter(|text| !text.is_empty())
}

fn compile_windows_resources() {
    println!("cargo::rerun-if-changed=../../assets/Oxel.ico");
    println!("cargo::rerun-if-changed=../../assets/oxel.rc");
    println!("cargo::rerun-if-env-changed=CARGO_PKG_VERSION");

    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR not set by Cargo"));
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".into());
    let major = std::env::var("CARGO_PKG_VERSION_MAJOR").unwrap_or_else(|_| "0".into());
    let minor = std::env::var("CARGO_PKG_VERSION_MINOR").unwrap_or_else(|_| "0".into());
    let patch = std::env::var("CARGO_PKG_VERSION_PATCH").unwrap_or_else(|_| "0".into());

    std::fs::copy("../../assets/Oxel.ico", out_dir.join("Oxel.ico")).expect("copy Oxel.ico to OUT_DIR");
    let template = std::fs::read_to_string("../../assets/oxel.rc").expect("read assets/oxel.rc");
    let escaped = version.replace('\\', "\\\\").replace('"', "\\\"");
    let generated = format!(
        "#define OXEL_VER_MAJOR {major}\n\
         #define OXEL_VER_MINOR {minor}\n\
         #define OXEL_VER_PATCH {patch}\n\
         #define OXEL_VER_STR \"{escaped}\"\n\
         {template}"
    );
    let rc_path = out_dir.join("oxel.rc");
    std::fs::write(&rc_path, generated).expect("write generated oxel.rc");
    embed_resource::compile(&rc_path, embed_resource::NONE).manifest_optional().expect("compile Windows resources");
}

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    // Written at each commit and switch. Without git, as in an archive of the source, there is no commit to name.
    if let Some(log) = git(&["rev-parse", "--path-format=absolute", "--git-path", "logs/HEAD"])
        && std::path::Path::new(&log).exists()
    {
        println!("cargo::rerun-if-changed={log}");
    }
    let commit = git(&["rev-parse", "--short=10", "HEAD"]).unwrap_or_else(|| "unknown commit".into());
    println!("cargo::rustc-env=OXEL_COMMIT={commit}");
    // Intel builds can import @rpath/libswiftCoreMedia.dylib through Apple's media frameworks.
    if std::env::var("TARGET").as_deref() == Ok("x86_64-apple-darwin") {
        println!("cargo::rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    }
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        compile_windows_resources();
    }
}
