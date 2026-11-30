//! Prepares a complete manual `tv setup` run for the archive route.
//!
//! Bring-up helper for hosts that cannot run `tv-setup` itself (for example
//! when the host's network policy blocks its outbound connections). It loads a
//! verified bundle, allocates an archive package, writes the signed archive
//! containing the exact driver command, and prints everything needed to stage
//! and launch the install by hand:
//!
//! ```sh
//! cargo run -p tv-root --example prepare_setup -- rooting/out/setup-bundle
//! ```
//!
//! Output is `key=value` lines followed by `push <local> <remote>` lines, one
//! per file that has to land on the TV. Launch `invocation=` with a callback
//! capture after pushing them, then remove the staging directory and both
//! `on-demand` files. The host directory holds a **private key** and is kept on
//! purpose; delete it when the install is done.

use std::path::PathBuf;
use tv_root::archive::Prepared;
use tv_root::bundle::Bundle;
use tv_root::fdet::Runtime;
use tv_root::setup::{self, SetupOptions};

fn main() {
    let root = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("rooting/out/setup-bundle"));
    let bundle = Bundle::load(&root).expect("load setup bundle");
    let runtime = Runtime::Net6;
    let prepared = Prepared::create().expect("create archive artifacts");
    let staging = prepared.staging().to_owned();
    let token = tv_root::inject::random_hex(8).expect("token");
    let run_dir = format!("/run/tv-setup-{token}");
    let options = SetupOptions::new(&root);
    let plan = setup::plan(&bundle, runtime, false, &staging, &run_dir);
    let command = setup::driver_command(&staging, &run_dir, &options);
    std::fs::write(prepared.directory().join("setup-plan"), &plan).expect("write setup plan");
    prepared.seal(runtime, &command).expect("seal archive");

    println!("package={}", prepared.package());
    println!("staging={staging}");
    println!("run_dir={run_dir}");
    println!("directory={}", prepared.directory().display());
    println!("invocation={}", prepared.invocation());
    println!("target_build={}", bundle.manifest.target_build);

    let push = |local: PathBuf, remote: String| {
        println!("push\t{}\t{}", local.display(), remote);
    };
    // Exactly the list stage_and_execute pushes, for the same staging layout.
    let (dll, config) = bundle.variant(runtime);
    for (name, path) in [
        ("FdetProbe.dll", &dll.path),
        ("FdetProbe.runtimeconfig.json", &config.path),
        ("tv-pkg", &bundle.manifest.tv_pkg.path),
        ("setup-driver.sh", &bundle.manifest.driver.path),
        (
            "persistence/parseinfo.sh",
            &bundle.manifest.persistence.hook.path,
        ),
        (
            "persistence/tv-apply.sh",
            &bundle.manifest.persistence.apply.path,
        ),
    ] {
        let local = bundle.path(path).expect("bundle path");
        push(local, format!("{staging}/{name}"));
    }
    push(
        bundle.root().join("setup-manifest.json"),
        format!("{staging}/setup-manifest.json"),
    );
    for unit in &bundle.manifest.persistence.units {
        let local = bundle.path(&unit.path).expect("unit path");
        push(local, format!("{staging}/{}", unit.path));
    }
    for package in &bundle.manifest.packages {
        let local = bundle.path(&package.path).expect("package path");
        push(local, format!("{staging}/{}", package.path));
    }
    push(
        prepared.directory().join("setup-plan"),
        format!("{staging}/setup-plan"),
    );

    // The archive route's own files, as archive::stage pushes them. The DLL
    // itself comes from the payload build directory, not the prepared one.
    let payload = std::env::var_os("TV_ARCHIVE_PAYLOAD")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("rooting/payloads/archive/out/modern"))
        .join(tv_root::archive::PAYLOAD_DLL);
    push(
        payload,
        format!("{staging}/{}", tv_root::archive::PAYLOAD_DLL),
    );
    for name in [
        tv_root::archive::RUNTIME_CONFIG.to_owned(),
        "public.pem".to_owned(),
        "passwd".to_owned(),
    ] {
        push(
            prepared.directory().join(&name),
            format!("{staging}/{name}"),
        );
    }
    let archive = prepared.archive_name();
    push(
        prepared.directory().join(&archive),
        format!("{}/{archive}", tv_root::archive::ON_DEMAND),
    );
    push(
        prepared.directory().join(format!("{archive}.signature")),
        format!("{}/{archive}.signature", tv_root::archive::ON_DEMAND),
    );
    println!(
        "# host key material is kept; remove {} when done",
        prepared.directory().display()
    );
    std::mem::forget(prepared);
}
