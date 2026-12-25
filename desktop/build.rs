use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=tauri.conf.json");
    println!("cargo:rerun-if-changed=capabilities");
    println!("cargo:rerun-if-changed=icons");
    println!("cargo:rerun-if-changed=ui/dist");

    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    let ui_dir = manifest_dir.join("ui");
    let dist_index = ui_dir.join("dist").join("index.html");

    if !dist_index.exists() && ui_dir.join("package.json").exists() {
        let repo_root = manifest_dir.parent().unwrap_or(&manifest_dir);
        let toolchain_dir = repo_root.join(".toolchain");
        let npm_cache = toolchain_dir.join("npm-cache");
        let npm_prefix = toolchain_dir.join("npm-global");
        let tmp_dir = toolchain_dir.join("tmp");
        let _ = std::fs::create_dir_all(&npm_cache);
        let _ = std::fs::create_dir_all(&npm_prefix);
        let _ = std::fs::create_dir_all(&tmp_dir);

        #[cfg(target_os = "windows")]
        let npm_bin = "npm.cmd";
        #[cfg(not(target_os = "windows"))]
        let npm_bin = "npm";

        let status = Command::new(npm_bin)
            .args(["run", "build"])
            .current_dir(&ui_dir)
            .env("npm_config_cache", &npm_cache)
            .env("npm_config_prefix", &npm_prefix)
            .env("TEMP", &tmp_dir)
            .env("TMP", &tmp_dir)
            .status();

        match status {
            Ok(st) if st.success() => {}
            Ok(st) => {
                panic!(
                    "Failed to build desktop/ui frontend (exit status: {st}). Run `.toolchain/invoke-npm.ps1 --prefix desktop/ui run build`."
                );
            }
            Err(err) => {
                panic!(
                    "desktop/ui/dist/index.html is missing and invoking `{npm_bin}` failed: {err}. Run `.toolchain/invoke-npm.ps1 --prefix desktop/ui run build`."
                );
            }
        }
    }

    tauri_build::build();
}
