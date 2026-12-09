//! A build from source names its commit. Releases get their version from the release workflow,
//! which sets HUM_RELEASE; anything else has only Cargo.toml's version, the next release's base,
//! which doesn't say which code it is.

fn main() {
    println!("cargo:rerun-if-env-changed=HUM_RELEASE");
    let commit = std::process::Command::new("git")
        .args(["rev-parse", "--short=7", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
    match commit {
        Some(c) if !c.is_empty() => {
            println!("cargo:rustc-env=HUM_COMMIT={c}");
            // Moves with every commit and checkout.
            for f in [".git/HEAD", ".git/logs/HEAD"] {
                if std::path::Path::new(f).exists() {
                    println!("cargo:rerun-if-changed={f}");
                }
            }
        }
        _ => println!("cargo:rerun-if-changed=build.rs"),
    }
}
