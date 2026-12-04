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

pub fn metadata(path: &Path) -> io::Result<Metadata> {
    let meta = regular(fs::symlink_metadata(path)?)?;
    #[cfg(windows)]
    if windows_file::is_reparse(&meta) {
        windows_file::check(&windows_file::probe(path)?)?;
    }
    Ok(meta)
}

/// Check the path before opening (including non-regular inputs such as pipes), then check the
/// open handle before reading.
pub fn open(path: &Path) -> io::Result<(File, Metadata)> {
    #[cfg(windows)]
    {
        windows_file::open(path)
    }
    #[cfg(not(windows))]
    {
        metadata(path)?;
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        let file = options.open(path)?;
        let meta = regular(file.metadata()?)?;
        Ok((file, meta))
    }
}

#[cfg(any(windows, test))]
fn name_surrogate(tag: u32) -> bool {
    // The name-surrogate bit covers symlinks, mount points and other redirecting tags.
    tag & 0x2000_0000 != 0
}

#[cfg(windows)]
mod windows_file {
    use super::*;
    use std::os::windows::{fs::{MetadataExt, OpenOptionsExt}, io::AsRawHandle};
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_READ_ATTRIBUTES, FileAttributeTagInfo, GetFileInformationByHandle,
        GetFileInformationByHandleEx,
    };

    pub(super) fn is_reparse(meta: &Metadata) -> bool {
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
    }

    pub(super) fn probe(path: &Path) -> io::Result<File> {
        OpenOptions::new().access_mode(FILE_READ_ATTRIBUTES.0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0).open(path)
    }

    pub(super) fn check(file: &File) -> io::Result<Metadata> {
        let meta = regular(file.metadata()?)?;
        if !is_reparse(&meta) { return Ok(meta); }
        let mut info = FILE_ATTRIBUTE_TAG_INFO::default();
        // The probe handle describes the final component without opening its data stream.
        unsafe {
            GetFileInformationByHandleEx(HANDLE(file.as_raw_handle()), FileAttributeTagInfo,
                (&mut info as *mut FILE_ATTRIBUTE_TAG_INFO).cast(), std::mem::size_of_val(&info) as u32)
        }.map_err(io::Error::from)?;
        if name_surrogate(info.ReparseTag) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, NOT_FILE));
        }
        Ok(meta)
    }

    fn identity(file: &File) -> io::Result<(u32, u32, u32)> {
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // Both handles remain open while their volume and file indices are compared.
        unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
            .map_err(io::Error::from)?;
        Ok((info.dwVolumeSerialNumber, info.nFileIndexHigh, info.nFileIndexLow))
    }

    pub(super) fn open(path: &Path) -> io::Result<(File, Metadata)> {
        regular(fs::symlink_metadata(path)?)?;
        let before = probe(path)?;
        check(&before)?;
        // Open the data normally so OneDrive or dedup can hydrate it through their filter.
        let file = File::open(path)?;
        let meta = check(&file)?;
        if identity(&before)? != identity(&file)? {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "The file changed while opening it."));
        }
        Ok((file, meta))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_name_surrogate_reparse_tags_redirect_the_path() {
        let (symlink, mount_point, lx_symlink) = (0xa000_000c, 0xa000_0003, 0xa000_001d);
        let (cloud, cloud_variant, dedup) = (0x9000_001a, 0x9000_f01a, 0x8000_0013);
        for tag in [symlink, mount_point, lx_symlink, 0x2000_1234] {
            assert!(name_surrogate(tag), "{tag:#x}");
        }
        for tag in [0, cloud, cloud_variant, dedup] {
            assert!(!name_surrogate(tag), "{tag:#x}");
        }
    }
}
