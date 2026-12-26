//! webappservice's database, which says what Samsung's Home starts for each
//! app and with which arguments.

use crate::pkgdb;
use std::ffi::CString;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

pub const DATABASE: &str = "/opt/dbspace/.webappservice.db";

/// One write to webappservice's database, then the database and its journal
/// get back the owner and SMACK label webappservice expects. Returns the
/// number of changed rows.
pub fn write(sql: &str, parameters: &[&str]) -> Result<usize, String> {
    let metadata = fs::metadata(DATABASE).map_err(|error| error.to_string())?;
    let label = smack_label(DATABASE);
    let changed = pkgdb::execute(DATABASE, sql, parameters)?;
    for path in [DATABASE.to_owned(), format!("{DATABASE}-journal")] {
        let Ok(c_path) = CString::new(path.as_str()) else {
            continue;
        };
        if !Path::new(&path).exists() {
            continue;
        }
        unsafe { libc::chown(c_path.as_ptr(), metadata.uid(), metadata.gid()) };
        if let Some(label) = &label {
            unsafe {
                libc::setxattr(
                    c_path.as_ptr(),
                    c"security.SMACK64".as_ptr(),
                    label.as_ptr().cast(),
                    label.len(),
                    0,
                )
            };
        }
    }
    Ok(changed)
}

fn smack_label(path: &str) -> Option<Vec<u8>> {
    let path = CString::new(path).ok()?;
    let name = c"security.SMACK64";
    let mut buffer = [0_u8; 256];
    let length = unsafe {
        libc::getxattr(
            path.as_ptr(),
            name.as_ptr(),
            buffer.as_mut_ptr().cast(),
            buffer.len(),
        )
    };
    (length > 0).then(|| buffer[..length as usize].to_vec())
}
