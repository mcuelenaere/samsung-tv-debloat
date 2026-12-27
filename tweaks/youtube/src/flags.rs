//! Samsung's own launch flags for YouTube, in webappservice's database.
//!
//! Vetro, and tv-patchd until v0.0.3, used them to give YouTube a proxy and
//! a content folder. Such a folder has CAs of its own, without ours, so
//! YouTube would no longer open: Samsung's flags are put back.

/// `native.userdata` from the package manifest of the YouTube button.
fn manifest_userdata(xml: &str) -> Option<String> {
    let key = xml.find("\"http://samsung.com/tv/metadata/native.userdata\"")?;
    let element_start = xml[..key].rfind('<')?;
    let element = &xml[element_start..element_start + xml[element_start..].find('>')?];
    let value = &element[element.find("value=\"")? + 7..];
    let value = &value[..value.find('"')?];
    Some(
        value
            .replace("&quot;", "\"")
            .replace("&apos;", "'")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&amp;", "&"),
    )
}

#[cfg(all(target_os = "linux", not(test)))]
pub use tv::reset;

#[cfg(all(target_os = "linux", not(test)))]
mod tv {
    use std::fs;
    use std::os::unix::fs::MetadataExt;
    use tv_tizen::{pkgdb, was};
    use tv_tweak::{log, STATE};

    const WRAPPER: &str = "9Ur5IzDKqV.TizenYouTube";
    const MANIFEST: &str = "/opt/share/packages/9Ur5IzDKqV.xml";
    const SELECT: &str = "SELECT reserved_string_6 FROM widgetinfo WHERE tizen_id = ?1";
    /// Changes nothing if the row moved on since it was read.
    const UPDATE: &str = "UPDATE widgetinfo SET reserved_string_6 = ?1 \
         WHERE tizen_id = ?2 AND reserved_string_6 = ?3";
    /// What tv-patchd until v0.0.3 kept: its content folder, and a CA with
    /// its key.
    const OLD_CONTENT: &str = "/opt/usr/home/owner/share/tvs";
    const OLD_FILES: &[&str] = &[
        "ca.cnf",
        "ca.crt",
        "ca.key",
        "ca.srl",
        "content.stamp",
        "leaf.crt",
        "leaf.csr",
        "leaf.ext",
        "leaf.key",
    ];

    /// Puts Samsung's flags back if others name a content folder. The row is
    /// not there for a while after every boot.
    pub fn reset() -> Result<(), String> {
        let rows = pkgdb::query_text(was::DATABASE, SELECT, &[WRAPPER])?;
        let Some(flags) = rows.first() else {
            return Ok(());
        };
        if flags.contains("--content=") {
            let samsungs = fs::read_to_string(MANIFEST)
                .ok()
                .and_then(|xml| super::manifest_userdata(&xml))
                .filter(|flags| !flags.contains("--content="))
                .ok_or("no flags in its manifest")?;
            if was::write(UPDATE, &[&samsungs, WRAPPER, flags])? != 1 {
                return Err("its flags changed while they were being written".into());
            }
            log(&format!("YouTube flags: {samsungs}"));
        }
        for file in OLD_FILES {
            let _ = fs::remove_file(format!("{STATE}/{file}"));
        }
        // Apps can write to the folder it is in, so only one of root's.
        if fs::symlink_metadata(OLD_CONTENT).is_ok_and(|data| data.is_dir() && data.uid() == 0) {
            fs::remove_dir_all(OLD_CONTENT).map_err(|error| error.to_string())?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn reads_the_manifest_value() {
    let xml = r#"<app><metadata key="http://samsung.com/tv/metadata/MountPath" value="/usr/apps/x"/>
        <metadata key="http://samsung.com/tv/metadata/native.userdata" value="--base_url=https://www.youtube.com/tv --dial_name=YouTube --use_eden --start_frag=#start"/></app>"#;
    assert_eq!(
        manifest_userdata(xml).as_deref(),
        Some("--base_url=https://www.youtube.com/tv --dial_name=YouTube --use_eden --start_frag=#start")
    );
    assert_eq!(manifest_userdata("<app/>"), None);
}
