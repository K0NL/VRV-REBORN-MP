use std::{
    fs::OpenOptions,
    io::IoSlice,
    path::{Path, PathBuf},
};

use anyhow::Context;
use tracing::warn;

use crate::{
    storage::{StorageFactoryExt, filesystem::opened_file::OurFileExt},
    torrent_state::{ManagedTorrentShared, TorrentMetadata},
};

use crate::storage::{StorageFactory, TorrentStorage};

use super::opened_file::{OpenedFile, open};

#[derive(Default, Clone, Copy)]
pub struct FilesystemStorageFactory {}

impl StorageFactory for FilesystemStorageFactory {
    type Storage = FilesystemStorage;

    fn create(
        &self,
        shared: &ManagedTorrentShared,
        _metadata: &TorrentMetadata,
    ) -> anyhow::Result<FilesystemStorage> {
        Ok(FilesystemStorage {
            output_folder: shared.options.output_folder.clone(),
            opened_files: Default::default(),
            info_hash: shared.info_hash.as_string(),
        })
    }

    fn clone_box(&self) -> crate::storage::BoxStorageFactory {
        self.boxed()
    }
}

pub struct FilesystemStorage {
    pub(crate) output_folder: PathBuf,
    pub(crate) opened_files: Vec<OpenedFile>,
    info_hash: String,
}

/// VRV: where the bytes of a file that wasn't chosen are kept: pieces of the files beside it
/// reach into it. No program takes it for a video, and no other torrent has the same.
pub fn part_path(output_folder: &Path, info_hash: &str, file_id: usize, name: &Path) -> PathBuf {
    let name = name.file_name().unwrap_or_default().to_string_lossy();
    // Names can be as long as the file system allows.
    let end = name.char_indices().map(|(i, c)| i + c.len_utf8()).take_while(|e| *e <= 160).last();
    output_folder.join(format!(
        "{}.{}-{file_id}.vrvpart",
        &name[..end.unwrap_or(0)],
        info_hash.get(..8).unwrap_or(info_hash)
    ))
}

impl FilesystemStorage {
    #[allow(dead_code)]
    pub(crate) fn take_fs(&self) -> anyhow::Result<Self> {
        Ok(Self {
            opened_files: self
                .opened_files
                .iter()
                .map(|f| f.take_clone())
                .collect::<anyhow::Result<Vec<_>>>()?,
            output_folder: self.output_folder.clone(),
            info_hash: self.info_hash.clone(),
        })
    }
}

impl TorrentStorage for FilesystemStorage {
    fn pread_exact(&self, file_id: usize, offset: u64, buf: &mut [u8]) -> anyhow::Result<()> {
        self.opened_files
            .get(file_id)
            .context("no such file")?
            .lock_read()?
            .pread_exact(offset, buf)
    }

    fn pwrite_all(&self, file_id: usize, offset: u64, buf: &[u8]) -> anyhow::Result<()> {
        let of = self.opened_files.get(file_id).context("no such file")?;
        of.begin()?;
        #[cfg(windows)]
        return of.try_mark_sparse()?.pwrite_all(offset, buf);
        #[cfg(not(windows))]
        return of.lock_read()?.pwrite_all(offset, buf);
    }

    fn pwrite_all_vectored(
        &self,
        file_id: usize,
        offset: u64,
        bufs: [IoSlice<'_>; 2],
    ) -> anyhow::Result<usize> {
        let of = self.opened_files.get(file_id).context("no such file")?;
        of.begin()?;
        #[cfg(windows)]
        return of.try_mark_sparse()?.pwrite_all_vectored(offset, bufs);
        #[cfg(not(windows))]
        return of.lock_read()?.pwrite_all_vectored(offset, bufs);
    }

    fn remove_file(&self, file_id: usize, filename: &Path) -> anyhow::Result<()> {
        // VRV: one that wasn't chosen has at most a part.
        let part = part_path(&self.output_folder, &self.info_hash, file_id, filename);
        for path in [part, self.output_folder.join(filename)] {
            match std::fs::remove_file(path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
        Ok(())
    }

    // VRV: see OpenedFile::want.
    fn want_file(&self, file_id: usize) -> anyhow::Result<bool> {
        self.opened_files.get(file_id).context("no such file")?.want()
    }

    fn ensure_file_length(&self, file_id: usize, len: u64) -> anyhow::Result<()> {
        let f = &self.opened_files.get(file_id).context("no such file")?;
        #[cfg(windows)]
        f.try_mark_sparse()?;
        Ok(f.lock_read()?.set_len(len)?)
    }

    // VRV: frees the range in the (sparse) file on Windows. Elsewhere the bytes stay.
    fn discard(&self, file_id: usize, offset: u64, len: u64) -> anyhow::Result<()> {
        let of = self.opened_files.get(file_id).context("no such file")?;
        #[cfg(windows)]
        super::sparse::zero_range(&*of.try_mark_sparse()?, offset, len)?;
        #[cfg(not(windows))]
        let _ = (of, offset, len);
        Ok(())
    }

    fn take(&self) -> anyhow::Result<Box<dyn TorrentStorage>> {
        Ok(Box::new(Self {
            opened_files: self
                .opened_files
                .iter()
                .map(|f| f.take_clone())
                .collect::<anyhow::Result<Vec<_>>>()?,
            output_folder: self.output_folder.clone(),
            info_hash: self.info_hash.clone(),
        }))
    }

    fn remove_directory_if_empty(&self, path: &Path) -> anyhow::Result<()> {
        let path = self.output_folder.join(path);
        if !path.is_dir() {
            anyhow::bail!("cannot remove dir: {path:?} is not a directory")
        }
        if std::fs::read_dir(&path)?.count() == 0 {
            std::fs::remove_dir(&path).with_context(|| format!("error removing {path:?}"))
        } else {
            warn!("did not remove {path:?} as it was not empty");
            Ok(())
        }
    }

    fn init(
        &mut self,
        shared: &ManagedTorrentShared,
        metadata: &TorrentMetadata,
    ) -> anyhow::Result<()> {
        let mut files = Vec::<OpenedFile>::new();
        // A drive that isn't there is an error, not a torrent without files.
        std::fs::create_dir_all(&self.output_folder)
            .with_context(|| format!("error creating {:?}", self.output_folder))?;
        for (file_id, file_details) in metadata.file_infos.iter().enumerate() {
            let mut full_path = self.output_folder.clone();
            let relative_path = &file_details.relative_filename;
            full_path.push(relative_path);

            if file_details.attrs.padding {
                files.push(OpenedFile::new_dummy());
                continue;
            };
            // VRV: only what's chosen is made (want_file). The rest has a part once
            // something of it comes along.
            if shared.options.allow_overwrite {
                let part = part_path(&self.output_folder, &self.info_hash, file_id, relative_path);
                files.push(if full_path.try_exists()? {
                    let _ = std::fs::remove_file(&part);
                    OpenedFile::new(full_path.clone(), open(&full_path, false)?)
                } else {
                    let f = if part.try_exists()? { Some(open(&part, false)?) } else { None };
                    OpenedFile::new_part(full_path, part, f)
                });
                continue;
            }
            std::fs::create_dir_all(full_path.parent().context("bug: no parent")?)?;
            let f = {
                // create_new does not seem to work with read(true), so calling this twice.
                OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .open(&full_path)
                    .with_context(|| {
                        format!(
                            "error creating a new file (because allow_overwrite = false) {:?}",
                            full_path
                        )
                    })?;
                OpenOptions::new().read(true).write(true).open(&full_path)?
            };
            files.push(OpenedFile::new(full_path.clone(), f));
        }

        self.opened_files = files;
        Ok(())
    }
}
