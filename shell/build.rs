fn main() {
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("rust-snip.manifest");
    println!("cargo:rerun-if-changed={}", manifest.display());
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        embed_icon("RustSnip", "rust-snip");
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
            manifest.display()
        );
    }
}

fn embed_icon(binary: &str, asset: &str) {
    use std::{env, path::PathBuf, process::Command};

    let resource = format!("{asset}.rc");
    println!("cargo:rerun-if-changed=assets/{resource}");
    println!("cargo:rerun-if-changed=assets/{asset}.ico");
    let output =
        PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR")).join(format!("{asset}.res"));
    let compile = |compiler: PathBuf| {
        Command::new(compiler)
            .current_dir("assets")
            .arg("/nologo")
            .arg("/fo")
            .arg(&output)
            .arg(&resource)
            .status()
    };
    let result = compile(PathBuf::from("rc.exe"))
        .or_else(|error| {
            if error.kind() != std::io::ErrorKind::NotFound {
                return Err(error);
            }
            let root = env::var_os("WindowsSdkDir")
                .map(PathBuf::from)
                .or_else(|| {
                    env::var_os("ProgramFiles(x86)")
                        .map(|path| PathBuf::from(path).join("Windows Kits/10"))
                })
                .ok_or(error)?;
            let host = match env::consts::ARCH {
                "x86_64" => "x64",
                "aarch64" => "arm64",
                _ => "x86",
            };
            let bin = root.join("bin");
            let compiler = std::fs::read_dir(&bin)?
                .filter_map(Result::ok)
                .map(|entry| entry.path().join(host).join("rc.exe"))
                .filter(|file| file.is_file())
                .max()
                .unwrap_or_else(|| bin.join(host).join("rc.exe"));
            compile(compiler)
        })
        .expect("run the Windows SDK resource compiler");
    assert!(result.success(), "compile {binary} resources");
    println!("cargo:rustc-link-arg-bin={binary}={}", output.display());
}
