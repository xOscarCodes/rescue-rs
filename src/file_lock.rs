//! An acquisition or recovery owns its directory lock for exactly one run.
use std::{fs::File, io};

pub(crate) struct FileLock(pub(crate) File);

impl FileLock {
    pub(crate) fn exclusive(file: File) -> io::Result<Self> {
        file.try_lock().map_err(io::Error::from)?;
        Ok(Self(file))
    }

    pub(crate) fn shared(file: File) -> io::Result<Self> {
        file.try_lock_shared().map_err(io::Error::from)?;
        Ok(Self(file))
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        // On Unix a concurrent fork can keep the open file description
        // alive until exec, even with CLOEXEC. Release the lock now so an
        // immediate retry after cancellation or early return can proceed.
        let _ = self.0.unlock();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_handle_cannot_prolong_a_finished_run() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let name = dir.path().join("lock");
        let owner = FileLock::exclusive(File::create_new(&name)?)?;
        let duplicate = owner.0.try_clone()?;
        let reader = || FileLock::shared(File::open(&name)?);
        assert!(reader().is_err());
        drop(owner);
        let first = reader()?;
        let second = reader()?;
        let reader_duplicate = first.0.try_clone()?;
        let writer = || FileLock::exclusive(File::options().read(true).write(true).open(&name)?);
        assert!(writer().is_err());
        drop(first);
        assert!(writer().is_err());
        drop(second);
        let _last = writer()?;
        drop((duplicate, reader_duplicate));
        Ok(())
    }
}
