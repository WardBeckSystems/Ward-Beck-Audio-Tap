// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The private shared memory folder (the same rule as wbs-mxl of Ward-Beck-Plugin-Core).
//!
//! Why: every user of a machine may make `/dev/shm/mxl` first and fill it with symbolic links, and the Tap would then
//! write over the files that the links name. So the Tap uses a folder only when nobody else can fill it.

use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};

/// Gives `shared` when it is private (made now when absent, so nobody else can make it later), else this user's own
/// folder `<name>-<user number>` beside it, else a path where nothing can be made or read.
///
/// Why: two users of one machine each get their own folder, and a folder that another user made is never written.
pub fn private_base(shared: &Path) -> PathBuf {
    if claim_private_folder(shared) {
        return shared.to_path_buf();
    }
    #[cfg(unix)]
    if let Some(name) = shared.file_name() {
        let own = shared.with_file_name(format!("{}-{}", name.to_string_lossy(), unsafe { libc::geteuid() }));
        if claim_private_folder(&own) {
            return own;
        }
    }
    PathBuf::from("/dev/null/mxl")
}

/// Makes `folder` (mode 0755) when it is absent, and tells if it is private (`is_private_folder`).
/// Why: making and then judging leaves no moment in which another user can put their folder in its place.
pub fn claim_private_folder(folder: &Path) -> bool {
    if let Some(parent) = folder.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o755);
    }
    // It may be there already: what is there is judged below.
    let _ = builder.create(folder);
    is_private_folder(folder)
}

/// Tells if `folder` is a real folder (not a symbolic link) that only this user or root can change. This user's own
/// folder that the group or others may write loses that permission here.
/// Why: only in such a folder can no other user put a link in the place of a file.
pub fn is_private_folder(folder: &Path) -> bool {
    let Ok(metadata) = fs::symlink_metadata(folder) else { return false };
    if !metadata.is_dir() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let mode = metadata.mode();
        if metadata.uid() == unsafe { libc::geteuid() } {
            mode & 0o022 == 0 || fs::set_permissions(folder, fs::Permissions::from_mode(mode & 0o7755)).is_ok()
        } else {
            metadata.uid() == 0 && mode & 0o002 == 0
        }
    }
    #[cfg(not(unix))]
    true
}

/// Gives the open options of a file in shared memory: a symbolic link in the file's place is refused (the `O_NOFOLLOW`
/// flag). Why: a link that got into the folder must not lead a write outside it.
pub fn open_options_without_links() -> OpenOptions {
    #[allow(unused_mut)]
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    options
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    #[test]
    fn a_folder_others_could_fill_is_not_used() {
        let root = std::env::temp_dir().join(format!("wbs-common-private-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let elsewhere = root.join("elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        // Absent: made, closed to the group and others.
        let fresh = root.join("fresh");
        assert_eq!(private_base(&fresh), fresh);
        assert_eq!(fs::metadata(&fresh).unwrap().permissions().mode() & 0o022, 0);
        // A symbolic link in its place: this user takes its own folder beside it.
        let shared = root.join("mxl");
        symlink(&elsewhere, &shared).unwrap();
        let own = root.join(format!("mxl-{}", unsafe { libc::geteuid() }));
        assert_eq!(private_base(&shared), own);
        // This user's own folder that others may write is closed to them.
        fs::set_permissions(&own, fs::Permissions::from_mode(0o777)).unwrap();
        assert!(is_private_folder(&own));
        assert_eq!(fs::metadata(&own).unwrap().permissions().mode() & 0o777, 0o755);
        // A link in the place of both: nothing can be made.
        fs::remove_dir(&own).unwrap();
        symlink(&elsewhere, &own).unwrap();
        assert!(fs::create_dir_all(private_base(&shared)).is_err());
        // A link in the place of a file is not followed.
        let victim = root.join("victim");
        fs::write(&victim, "keep").unwrap();
        symlink(&victim, fresh.join("ring.header")).unwrap();
        assert!(open_options_without_links().write(true).create(true).truncate(true).open(fresh.join("ring.header")).is_err());
        assert_eq!(fs::read_to_string(&victim).unwrap(), "keep");
        let _ = fs::remove_dir_all(&root);
    }
}
