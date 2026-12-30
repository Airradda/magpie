use super::{BrowserError, BrowserProfile, BrowserResult, ProfileStorage};
use rustix::fs::{Mode, OFlags, openat};
use std::{
    fs::{DirBuilder, File, TryLockError},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
};

/// Exclusive Linux storage claim. Keep this alive until both the native
/// WebView and its dedicated WebContext have been released.
#[derive(Debug)]
pub struct ProfileLease {
    path: PathBuf,
    _directory: File,
}

impl ProfileLease {
    /// The host supplies a dedicated root beneath trusted application storage.
    /// Ephemeral sessions do not touch disk.
    pub fn acquire(profile: &BrowserProfile) -> BrowserResult<Option<Self>> {
        profile.plugin_id.validate()?;
        let ProfileStorage::Persistent { root_dir } = &profile.storage else {
            return Ok(None);
        };
        profile.persistent_data_dir()?;
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(root_dir)
            .map_err(storage)?;
        let root = root_dir.canonicalize().map_err(storage)?;
        let parent = File::from(
            rustix::fs::open(
                &root,
                OFlags::DIRECTORY | OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(storage)?,
        );
        check_private(&parent)?;
        let name = profile.plugin_id.0.as_str();
        let path = root.join(name);
        // Wry passes a lossy UTF-8 path to WebKitGTK. Reject lossy aliases.
        if path.to_str().is_none() {
            return Err(storage("profile path must be UTF-8"));
        }
        match rustix::fs::mkdirat(&parent, name, Mode::RWXU) {
            Ok(()) | Err(rustix::io::Errno::EXIST) => {}
            Err(error) => return Err(storage(error)),
        }
        let directory = File::from(
            openat(
                &parent,
                name,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(storage)?,
        );
        check_private(&directory)?;
        match directory.try_lock() {
            Ok(()) => Ok(Some(Self {
                path,
                _directory: directory,
            })),
            Err(TryLockError::WouldBlock) => Err(BrowserError::PersistentProfileInUse(path)),
            Err(TryLockError::Error(error)) => Err(storage(error)),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

fn check_private(directory: &File) -> BrowserResult<()> {
    let metadata = directory.metadata().map_err(storage)?;
    if !metadata.is_dir()
        || metadata.uid() != rustix::process::geteuid().as_raw()
        || metadata.mode() & 0o077 != 0
    {
        return Err(storage(
            "expected a private directory owned by the current user",
        ));
    }
    Ok(())
}

fn storage(error: impl ToString) -> BrowserError {
    BrowserError::InvalidPersistentProfileStorage(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::PluginProfileId;
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn profile(root: &Path, id: &str) -> BrowserProfile {
        BrowserProfile {
            plugin_id: PluginProfileId(id.into()),
            storage: ProfileStorage::Persistent {
                root_dir: root.to_owned(),
            },
        }
    }

    #[test]
    fn exclusive_across_root_aliases_and_released_on_drop() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("profiles");
        let first = profile(&root, "one");
        let lease = ProfileLease::acquire(&first).unwrap().unwrap();
        let alias = temp.path().join("alias");
        symlink(&root, &alias).unwrap();
        assert!(matches!(
            ProfileLease::acquire(&profile(&alias, "one")),
            Err(BrowserError::PersistentProfileInUse(_))
        ));
        let other = ProfileLease::acquire(&profile(&root, "two"))
            .unwrap()
            .unwrap();
        fs::write(lease.path().join("marker"), b"one").unwrap();
        assert!(!other.path().join("marker").exists());
        drop(lease);
        let reopened = ProfileLease::acquire(&first).unwrap().unwrap();
        assert_eq!(fs::read(reopened.path().join("marker")).unwrap(), b"one");
    }

    #[test]
    fn rejects_redirected_and_shared_storage() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("profiles");
        let first = profile(&root, "first");
        drop(ProfileLease::acquire(&first).unwrap());
        symlink(root.join("first"), root.join("second")).unwrap();
        assert!(ProfileLease::acquire(&profile(&root, "second")).is_err());
        fs::set_permissions(root.join("first"), fs::Permissions::from_mode(0o755)).unwrap();
        assert!(ProfileLease::acquire(&first).is_err());
        fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(ProfileLease::acquire(&profile(&root, "third")).is_err());
        assert!(!root.join("third").exists());
    }
}
