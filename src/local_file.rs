//! Local inputs to attachment, upload and import workflows.
use std::fs::{self, File, Metadata, OpenOptions};
use std::io;
use std::path::Path;

pub const FOLDER: &str = "Drop individual files. Folders cannot be dropped.";
pub const NOT_FILE: &str = "Use a regular file instead of a link or special file.";

fn regular(meta: Metadata) -> io::Result<Metadata> {
    if meta.is_file() { return Ok(meta); }
    Err(io::Error::new(io::ErrorKind::InvalidInput, if meta.is_dir() { FOLDER } else { NOT_FILE }))
}

pub fn metadata(path: &Path) -> io::Result<Metadata> { regular(fs::symlink_metadata(path)?) }

/// Check the path before opening (including non-regular inputs such as pipes), then check the
/// open handle before reading. Open the final component without following links.
pub fn open(path: &Path) -> io::Result<(File, Metadata)> {
    metadata(path)?;
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let meta = regular(file.metadata()?)?;
    Ok((file, meta))
}
