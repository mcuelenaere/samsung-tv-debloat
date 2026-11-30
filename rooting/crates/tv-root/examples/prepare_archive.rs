//! Writes the archive-route artifacts for one command and prints their paths.
//!
//! This is a bring-up helper for manual on-TV validation: it produces exactly
//! what `archive::execute_once` stages, but leaves the files in place so they
//! can be pushed and launched by hand (or by a transport that the host's
//! network policy permits).
//!
//! ```sh
//! cargo run -p tv-root --example prepare_archive -- 'id'
//! ```
//!
//! The directory contains a **private key**, is created mode 0700 and is
//! intentionally not deleted: remove it when the validation is done.

use tv_root::archive;
use tv_root::fdet::Runtime;

fn main() {
    let command = std::env::args().nth(1).unwrap_or_else(|| "id".to_owned());
    let prepared = archive::prepare(Runtime::Net6, &command).expect("prepare archive artifacts");
    println!("package={}", prepared.package());
    println!("staging={}", prepared.staging());
    println!("directory={}", prepared.directory().display());
    println!("archive={}", prepared.archive_name());
    println!("invocation={}", prepared.invocation());
    // Keep the artifacts for the manual run; the normal path deletes them on drop.
    std::mem::forget(prepared);
}
