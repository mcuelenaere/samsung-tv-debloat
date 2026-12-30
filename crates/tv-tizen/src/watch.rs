//! inotify on a few directories: wait until a file of interest changes and
//! the writes have settled. Directories that do not exist yet are watched
//! through their nearest existing ancestor and attached once they appear.
use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, CString, OsStr};
use std::io;
use std::mem::size_of;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr;
use std::time::{Duration, Instant};

const MASK: u32 = libc::IN_CLOSE_WRITE
    | libc::IN_MOVED_TO
    | libc::IN_MOVED_FROM
    | libc::IN_CREATE
    | libc::IN_DELETE
    | libc::IN_MODIFY
    | libc::IN_DELETE_SELF
    | libc::IN_MOVE_SELF;

const ANCESTOR_MASK: u32 =
    libc::IN_CREATE | libc::IN_MOVED_TO | libc::IN_DELETE_SELF | libc::IN_MOVE_SELF;

const REMOVED: u32 = libc::IN_DELETE_SELF | libc::IN_MOVE_SELF | libc::IN_IGNORED;

pub struct Watch {
    fd: libc::c_int,
    /// Active watches on the requested directories (`wd -> path`).
    targets: HashMap<libc::c_int, PathBuf>,
    /// Requested directories that do not exist yet.
    pending: Vec<PathBuf>,
    /// Watches on the nearest existing ancestors of `pending` (`wd -> path`).
    ancestors: HashMap<libc::c_int, PathBuf>,
}

impl Watch {
    pub fn new(dirs: &[&str]) -> io::Result<Self> {
        let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let mut pending = Vec::new();
        for dir in dirs {
            CString::new(*dir).map_err(|_| io::ErrorKind::InvalidInput)?;
            let path: PathBuf = Path::new(dir).components().collect();
            if !pending.contains(&path) {
                pending.push(path);
            }
        }
        let mut watch = Self {
            fd,
            targets: HashMap::new(),
            pending,
            ancestors: HashMap::new(),
        };
        watch.sync()?;
        Ok(watch)
    }

    /// Blocks until a file whose name `wanted` accepts changes (or a missing
    /// watched directory appears or disappears), then until `quiet` has passed
    /// without another such change.
    pub fn wait(&mut self, wanted: impl Fn(&str) -> bool, quiet: Duration) -> io::Result<()> {
        while !self.read(&wanted)? {}
        let mut deadline = Instant::now() + quiet;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let mut poll = libc::pollfd {
                fd: self.fd,
                events: libc::POLLIN,
                revents: 0,
            };
            let millis = left.as_millis().min(i32::MAX as u128) as i32;
            match unsafe { libc::poll(&mut poll, 1, millis) } {
                0 => return Ok(()),
                ready if ready < 0 => {
                    let error = io::Error::last_os_error();
                    if error.kind() != io::ErrorKind::Interrupted {
                        return Err(error);
                    }
                }
                _ => {
                    if self.read(&wanted)? {
                        deadline = Instant::now() + quiet;
                    }
                }
            }
        }
    }

    /// Attach any `pending` directories that exist now, and watch the nearest
    /// existing ancestor of each one still missing. Returns whether at least
    /// one previously-pending directory was attached.
    fn sync(&mut self) -> io::Result<bool> {
        let mut attached = false;
        loop {
            let mut remaining = Vec::new();
            let pending = std::mem::take(&mut self.pending);
            let mut iter = pending.into_iter();
            while let Some(path) = iter.next() {
                match add_watch(self.fd, &path, MASK) {
                    Ok(wd) => {
                        self.ancestors.remove(&wd);
                        self.targets.insert(wd, path);
                        attached = true;
                    }
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {
                        remaining.push(path);
                    }
                    Err(error) => {
                        remaining.push(path);
                        remaining.extend(iter);
                        self.pending = remaining;
                        return Err(error);
                    }
                }
            }
            self.pending = remaining;

            let mut needed = HashSet::new();
            let mut added_ancestor = false;
            for target in &self.pending {
                let mut current = target.parent();
                let watched = loop {
                    let ancestor = match current {
                        Some(path) if !path.as_os_str().is_empty() => path,
                        Some(_) => Path::new("."),
                        None => break false,
                    };
                    if self.targets.values().any(|existing| existing == ancestor) {
                        break true;
                    }
                    if let Some((&wd, _)) = self
                        .ancestors
                        .iter()
                        .find(|(_, existing)| existing.as_path() == ancestor)
                    {
                        needed.insert(wd);
                        break true;
                    }
                    match add_watch(self.fd, ancestor, ANCESTOR_MASK | libc::IN_MASK_ADD) {
                        Ok(wd) => {
                            if !self.targets.contains_key(&wd) {
                                if self.ancestors.insert(wd, ancestor.to_path_buf()).is_none() {
                                    added_ancestor = true;
                                }
                                needed.insert(wd);
                            }
                            break true;
                        }
                        Err(error) if error.kind() == io::ErrorKind::NotFound => {
                            current = ancestor.parent();
                        }
                        Err(error) => return Err(error),
                    }
                };
                if !watched {
                    return Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        format!("watch {}: no existing ancestor", target.display()),
                    ));
                }
            }

            let stale: Vec<libc::c_int> = self
                .ancestors
                .keys()
                .copied()
                .filter(|wd| !needed.contains(wd))
                .collect();
            for wd in stale {
                self.ancestors.remove(&wd);
                unsafe { libc::inotify_rm_watch(self.fd, wd) };
            }

            // Re-check `pending` once after arming a new ancestor watch so a
            // directory created right before the ancestor watch is not missed.
            if !added_ancestor {
                return Ok(attached);
            }
        }
    }

    fn matches_pending(&self, parent: &Path, name: &OsStr) -> bool {
        self.pending
            .iter()
            .any(|target| next_component(parent, target) == Some(name))
    }

    /// One read of queued events; whether any named a wanted file or attached a
    /// missing directory. A queue overflow counts as a match.
    fn read(&mut self, wanted: &impl Fn(&str) -> bool) -> io::Result<bool> {
        let mut buffer = [0_u8; 4096];
        let length = unsafe { libc::read(self.fd, buffer.as_mut_ptr().cast(), buffer.len()) };
        if length < 0 {
            let error = io::Error::last_os_error();
            return match error.kind() {
                io::ErrorKind::Interrupted => Ok(false),
                _ => Err(error),
            };
        }
        let length = length as usize;
        let header = size_of::<libc::inotify_event>();
        let (mut offset, mut matched, mut need_sync) = (0, false, false);
        while offset + header <= length {
            // SAFETY: the kernel wrote a whole event header here.
            let event: libc::inotify_event =
                unsafe { ptr::read_unaligned(buffer.as_ptr().add(offset).cast()) };
            let start = offset + header;
            let end = (start + event.len as usize).min(length);
            let raw_name = CStr::from_bytes_until_nul(&buffer[start..end])
                .map(CStr::to_bytes)
                .unwrap_or(&[]);
            offset = start + event.len as usize;

            if event.mask & libc::IN_Q_OVERFLOW != 0 {
                matched = true;
                need_sync = true;
                continue;
            }
            if let Some(target_path) = self.targets.get(&event.wd).cloned() {
                if event.mask & REMOVED != 0 {
                    self.targets.remove(&event.wd);
                    if event.mask & libc::IN_IGNORED == 0 {
                        unsafe { libc::inotify_rm_watch(self.fd, event.wd) };
                    }
                    if !self.pending.contains(&target_path) {
                        self.pending.push(target_path);
                    }
                    need_sync = true;
                    matched = true;
                } else {
                    let name = String::from_utf8_lossy(raw_name);
                    matched |= wanted(&name);
                    if event.mask & (libc::IN_CREATE | libc::IN_MOVED_TO) != 0
                        && self.matches_pending(&target_path, OsStr::from_bytes(raw_name))
                    {
                        need_sync = true;
                    }
                }
            } else if let Some(ancestor_path) = self.ancestors.get(&event.wd).cloned() {
                if event.mask & REMOVED != 0 {
                    self.ancestors.remove(&event.wd);
                    if event.mask & libc::IN_IGNORED == 0 {
                        unsafe { libc::inotify_rm_watch(self.fd, event.wd) };
                    }
                    need_sync = true;
                } else if event.mask & (libc::IN_CREATE | libc::IN_MOVED_TO) != 0
                    && self.matches_pending(&ancestor_path, OsStr::from_bytes(raw_name))
                {
                    need_sync = true;
                }
            }
        }
        if need_sync {
            matched |= self.sync()?;
        }
        Ok(matched)
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        unsafe { libc::close(self.fd) };
    }
}

fn add_watch(fd: libc::c_int, path: &Path, mask: u32) -> io::Result<libc::c_int> {
    let c_path = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let wd = unsafe { libc::inotify_add_watch(fd, c_path.as_ptr(), mask) };
    if wd < 0 {
        let error = io::Error::last_os_error();
        return Err(io::Error::new(
            error.kind(),
            format!("watch {}: {error}", path.display()),
        ));
    }
    Ok(wd)
}

fn next_component<'a>(ancestor: &Path, target: &'a Path) -> Option<&'a OsStr> {
    target
        .strip_prefix(ancestor)
        .ok()?
        .components()
        .next()
        .map(|component| component.as_os_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::mpsc;
    use std::thread;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "tv-tizen-watch-{name}-{}-{}",
                std::process::id(),
                Instant::now().elapsed().as_nanos()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn watches_existing_dir_while_missing_sibling_appears_later() {
        let root = TempDir::new("sibling");
        let existing = root.0.join("dbspace");
        let missing = root.0.join("tv-suite");
        fs::create_dir(&existing).unwrap();

        let existing_s = existing.to_str().unwrap().to_owned();
        let missing_s = missing.to_str().unwrap().to_owned();
        let mut watch = Watch::new(&[&existing_s, &missing_s]).unwrap();

        let (tx, rx) = mpsc::channel();
        let worker = thread::spawn(move || {
            for step in 0..3 {
                watch
                    .wait(
                        |name| name == "db" || name == "home-row",
                        Duration::from_millis(50),
                    )
                    .unwrap();
                tx.send(step).unwrap();
            }
        });

        // Unrelated file in parent of missing dir must not wake the watcher.
        fs::write(root.0.join("unrelated"), b"x").unwrap();
        assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());

        // Event in the already-existing dir wakes even before `missing` exists.
        fs::write(existing.join("db"), b"1").unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), 0);

        // Creating the missing dir attaches it and wakes once.
        fs::create_dir(&missing).unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), 1);

        // Subsequent file written inside the newly-appeared dir wakes too.
        fs::write(missing.join("home-row"), b"row").unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), 2);

        worker.join().unwrap();
    }

    #[test]
    fn attaches_multilevel_missing_dir_and_reattaches_after_delete() {
        let root = TempDir::new("nested");
        let target = root.0.join("a").join("b");
        let target_s = target.to_str().unwrap().to_owned();
        let mut watch = Watch::new(&[&target_s]).unwrap();

        let (tx, rx) = mpsc::channel();
        let worker = thread::spawn(move || {
            for step in 0..4 {
                watch
                    .wait(|name| name == "data", Duration::from_millis(50))
                    .unwrap();
                tx.send(step).unwrap();
            }
        });

        // Intermediate dir alone does not wake; creating the leaf does.
        fs::create_dir(root.0.join("a")).unwrap();
        assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
        fs::create_dir(&target).unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), 0);

        // Deleting the watched dir wakes and re-arms its parent.
        fs::remove_dir(&target).unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), 1);

        // Recreating the dir re-attaches it and wakes.
        fs::create_dir(&target).unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), 2);

        // File in the recreated dir wakes.
        fs::write(target.join("data"), b"ok").unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), 3);

        worker.join().unwrap();
    }
}
