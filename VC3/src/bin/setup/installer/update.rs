use anyhow::{Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsString,
    fs::{self, File},
    io::{self, Read, Write},
    os::windows::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    ptr::null,
};
use uuid::Uuid;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, MoveFileW, ReplaceFileW,
};

pub(super) type Hash = [u8; 32];

pub(super) fn check_path(path: &Path) -> Result<()> {
    for parent in path.ancestors() {
        match fs::symlink_metadata(parent) {
            Ok(metadata) => ensure!(
                metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
                "Для установки выберите папку без перенаправлений: {}",
                parent.display()
            ),
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

fn existing(path: &Path) -> Result<Option<Hash>> {
    check_path(path)?;
    let mut input = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut digest = Sha256::new();
    io::copy(&mut input, &mut digest)?;
    Ok(Some(digest.finalize().into()))
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn move_new(source: &Path, target: &Path) -> io::Result<()> {
    if unsafe { MoveFileW(wide(source).as_ptr(), wide(target).as_ptr()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn replace(source: &Path, target: &Path, backup: Option<&Path>) -> io::Result<()> {
    let backup = backup.map(wide);
    let result = unsafe {
        ReplaceFileW(
            wide(target).as_ptr(),
            wide(source).as_ptr(),
            backup.as_ref().map_or(null(), |name| name.as_ptr()),
            0,
            null(),
            null(),
        )
    };
    if result == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

struct Change {
    path: PathBuf,
    stage: PathBuf,
    backup: PathBuf,
    original: Option<Hash>,
    expected: Hash,
    keep: bool,
    applied: bool,
}

impl Change {
    fn apply(&mut self) -> Result<()> {
        ensure!(
            existing(&self.stage)? == Some(self.expected),
            "Не прошла проверка файла {}",
            self.path.display()
        );
        ensure!(
            existing(&self.path)? == self.original,
            "Файл был изменён во время установки: {}",
            self.path.display()
        );
        if self.original.is_some() {
            replace(&self.stage, &self.path, Some(&self.backup))?;
        } else {
            move_new(&self.stage, &self.path)?;
        }
        self.applied = true;
        Ok(())
    }

    fn finish(&self, committed: bool) -> Result<()> {
        check_path(&self.path)?;
        if !self.applied {
            if self.backup.try_exists()? && !self.path.try_exists()? {
                move_new(&self.backup, &self.path)?;
            }
            if self.stage.try_exists()? {
                fs::remove_file(&self.stage)?;
            }
        } else if committed {
            if !self.keep && self.original.is_some() {
                fs::remove_file(&self.backup)?;
            }
        } else {
            ensure!(existing(&self.path)? == Some(self.expected), "Файл изменён");
            if self.original.is_some() {
                replace(&self.backup, &self.path, None)?;
            } else {
                fs::remove_file(&self.path)?;
            }
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Update {
    changes: Vec<Change>,
    created: Vec<PathBuf>,
    committed: bool,
}

impl Update {
    pub(super) fn run<Output>(prepare: impl FnOnce(&mut Self) -> Result<Output>) -> Result<Output> {
        let mut update = Self::default();
        let result = prepare(&mut update).and_then(|output| {
            for change in &mut update.changes {
                change.apply()?;
            }
            update.committed = true;
            Ok(output)
        });
        update.finish()?;
        result
    }

    fn create(
        &mut self,
        path: &Path,
        original: Option<Hash>,
        expected: Hash,
        keep: bool,
    ) -> Result<File> {
        check_path(path)?;
        let mut missing = Vec::new();
        for parent in path.ancestors().skip(1) {
            if parent.try_exists()? {
                break;
            }
            missing.push(parent);
        }
        for parent in missing.into_iter().rev() {
            fs::create_dir(parent)?;
            self.created.push(parent.to_owned());
        }
        let suffix = Uuid::new_v4().simple();
        let sibling = |extension: &str| {
            let mut name = OsString::from(path);
            name.push(format!(".voice-{suffix}.{extension}"));
            PathBuf::from(name)
        };
        let stage = sibling("tmp");
        let file = File::create_new(&stage)?;
        self.changes.push(Change {
            path: path.to_owned(),
            stage,
            backup: sibling("bak"),
            original,
            expected,
            keep,
            applied: false,
        });
        Ok(file)
    }

    pub(super) fn stage(
        &mut self,
        path: &Path,
        package: &mut File,
        size: u64,
        hash: Hash,
    ) -> Result<PathBuf> {
        let original = existing(path)?;
        let mut output = if original == Some(hash) {
            None
        } else {
            Some(self.create(path, original, hash, false)?)
        };
        let mut digest = Sha256::new();
        let mut buffer = vec![0; 1024 * 1024];
        let mut input = package.take(size);
        while input.limit() > 0 {
            let count = input.read(&mut buffer)?;
            ensure!(count > 0, "Неполный установщик.");
            digest.update(&buffer[..count]);
            if let Some(file) = &mut output {
                file.write_all(&buffer[..count])?;
            }
        }
        ensure!(
            Hash::from(digest.finalize()) == hash,
            "Не прошла проверка файла {}",
            path.display()
        );
        Ok(if output.is_some() {
            self.changes.last().unwrap().stage.clone()
        } else {
            path.to_owned()
        })
    }

    pub(super) fn write(
        &mut self,
        path: &Path,
        before: Option<&[u8]>,
        bytes: &[u8],
        keep: bool,
    ) -> Result<()> {
        if before != Some(bytes) {
            let original = before.map(|data| Sha256::digest(data).into());
            self.create(path, original, Sha256::digest(bytes).into(), keep)?
                .write_all(bytes)?;
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        let mut failed = Vec::new();
        for change in self.changes.drain(..).rev() {
            if change.finish(self.committed).is_err() {
                failed.push(change.path.display().to_string());
            }
        }
        if !self.committed {
            for folder in self.created.drain(..).rev() {
                let _ = fs::remove_dir(folder);
            }
        }
        if !failed.is_empty() {
            let reason = if self.committed {
                "Установлено, но остались резервные файлы"
            } else {
                "Не удалось завершить откат"
            };
            bail!("{reason}: {}", failed.join(", "));
        }
        Ok(())
    }
}

impl Drop for Update {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}
