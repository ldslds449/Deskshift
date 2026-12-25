fn main() {
    build_info();
    println!("cargo:rerun-if-changed=deskshift.rc");
    println!("cargo:rerun-if-changed=assets/deskshift.ico");
    embed_resource::compile_for(
        "deskshift.rc",
        &["deskshift", "deskshift-cli"],
        embed_resource::NONE,
    )
    .manifest_required()
    .expect("failed to embed DeskShift icon");
}

/// `DESKSHIFT_BUILD`: the commit and its date, to tell builds of the same
/// version apart. Empty without Git.
fn build_info() {
    for path in ["src", "Cargo.toml", ".git/logs/HEAD"] {
        if std::path::Path::new(path).exists() {
            println!("cargo:rerun-if-changed={path}");
        }
    }
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git").args(args).output().ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
    };
    let commit = git(&["log", "-1", "--format=%h, %cs"]).unwrap_or_default();
    let changed =
        git(&["status", "--porcelain", "--", "src", "Cargo.toml"]).is_some_and(|s| !s.is_empty());
    let build = if changed && !commit.is_empty() {
        format!("{commit}, modified")
    } else {
        commit
    };
    println!("cargo:rustc-env=DESKSHIFT_BUILD={build}");
}
