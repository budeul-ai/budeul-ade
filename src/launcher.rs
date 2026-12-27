//! Only administrators select the executable. Walk trusted ancestors, pin the
//! file identity for this listener, and on Linux execute the checked descriptor.
use crate::Result;
use nix::{
    fcntl::{OFlag, openat},
    sys::stat::Mode,
    unistd::Uid,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{File, Metadata},
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
};

const BAD: crate::Error = crate::Error::UntrustedLauncherPath;

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Launcher {
    device: u64,
    inode: u64,
    change_time: i64,
    change_ns: i64,
    length: u64,
}

fn trusted_owner(meta: &Metadata) -> bool {
    meta.uid() == 0 || meta.uid() == Uid::effective().as_raw()
}

fn open(path: &Path) -> Result<(File, Launcher)> {
    let mut parts = path.components().peekable();
    if parts.next() != Some(Component::RootDir) {
        return Err(BAD);
    }
    let mut file = File::open("/").map_err(|_| BAD)?;
    let flags = OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC | OFlag::O_RDONLY | OFlag::O_NONBLOCK;
    while let Some(part) = parts.next() {
        let Component::Normal(name) = part else {
            return Err(BAD);
        };
        let parent = file.metadata().map_err(|_| BAD)?;
        // A root-owned sticky directory protects a trusted child's name.
        let sticky = parent.uid() == 0 && parent.mode() & 0o1000 != 0;
        if !parent.is_dir() || !trusted_owner(&parent) || (parent.mode() & 0o022 != 0 && !sticky) {
            return Err(BAD);
        }
        let flags = if parts.peek().is_some() {
            flags | OFlag::O_DIRECTORY
        } else {
            flags
        };
        file = File::from(openat(&file, name, flags, Mode::empty()).map_err(|_| BAD)?);
    }
    let meta = file.metadata().map_err(|_| BAD)?;
    if !meta.is_file()
        || !trusted_owner(&meta)
        || meta.mode() & 0o6022 != 0
        || meta.mode() & 0o111 == 0
    {
        return Err(crate::Error::UnsafeLauncherPermissions);
    }
    Ok((
        file,
        Launcher {
            device: meta.dev(),
            inode: meta.ino(),
            change_time: meta.ctime(),
            change_ns: meta.ctime_nsec(),
            length: meta.len(),
        },
    ))
}

impl Launcher {
    pub fn pin(path: &Path) -> Result<Self> {
        open(path).map(|(_, identity)| identity)
    }

    pub fn verified(&self, path: &Path) -> Result<(File, PathBuf)> {
        let (file, identity) = open(path)?;
        if *self != identity {
            return Err(crate::Error::LauncherChanged);
        }
        #[cfg(target_os = "linux")]
        let executable = {
            use nix::fcntl::{FcntlArg, FdFlag, fcntl};
            use std::os::fd::AsRawFd;
            // A script interpreter reopens this descriptor after exec. The
            // supervisor has not created its IO threads at this point.
            fcntl(&file, FcntlArg::F_SETFD(FdFlag::empty())).map_err(|_| BAD)?;
            PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()))
        };
        #[cfg(not(target_os = "linux"))]
        let executable = path.to_owned();
        Ok((file, executable))
    }
}
