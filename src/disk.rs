//! Optional private, versioned cache. Only manage files created in our own namespace.
use std::{
    fs,
    io::{self, Write},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
#[derive(Clone)]
pub struct Disk(Arc<Mutex<Store>>);
struct Store {
    dir: PathBuf,
    capacity: u64,
    ttl: Duration,
}
impl Store {
    fn prune(&self) -> io::Result<()> {
        let mut entries = Vec::new();
        for item in fs::read_dir(&self.dir)? {
            let item = item?;
            let name = item.file_name();
            let Some(name) = name.to_str() else { continue };
            if name.len() != 68
                || !name.ends_with(".img")
                || !name.as_bytes()[..64].iter().all(u8::is_ascii_hexdigit)
                || !item.file_type()?.is_file()
            {
                continue;
            }
            let meta = item.metadata()?;
            let modified = meta.modified()?;
            if modified.elapsed().unwrap_or_default() >= self.ttl {
                fs::remove_file(item.path())?;
                continue;
            }
            entries.push((modified, item.path(), meta.len()));
        }
        entries.sort_unstable();
        let mut sum = 0u64;
        for (_, path, len) in entries.into_iter().rev() {
            if sum.saturating_add(len) > self.capacity {
                fs::remove_file(path)?
            } else {
                sum += len
            }
        }
        Ok(())
    }
}
impl Disk {
    pub fn open(root: PathBuf, capacity: u64, ttl: Duration) -> io::Result<Self> {
        let dir = root.join("rkroki-images-v1");
        fs::create_dir_all(&dir)?;
        let store = Store { dir, capacity, ttl };
        store.prune()?;
        Ok(Self(Arc::new(Mutex::new(store))))
    }
    pub(crate) async fn get(self, key: String) -> Option<Vec<u8>> {
        tokio::task::spawn_blocking(move || {
            let s = self.0.lock().ok()?;
            let path = s.dir.join(key);
            let meta = fs::symlink_metadata(&path).ok()?;
            if !meta.is_file() || meta.len() > s.capacity.min(96 << 20) + 32 {
                return None;
            }
            if meta.modified().ok()?.elapsed().unwrap_or_default() >= s.ttl {
                let _ = fs::remove_file(path);
                return None;
            }
            let mut data = fs::read(path).ok()?;
            let n = data.len().checked_sub(32)?;
            if blake3::hash(&data[..n]).as_bytes() != &data[n..] {
                return None;
            }
            data.truncate(n);
            Some(data)
        })
        .await
        .ok()
        .flatten()
    }
    pub(crate) async fn put(self, key: String, data: axum::body::Bytes) {
        let result = tokio::task::spawn_blocking(move || -> io::Result<()> {
            let s = self.0.lock().unwrap();
            if data.len() as u64 + 32 > s.capacity {
                return Ok(());
            }
            let tmp = s.dir.join(format!("{key}.{}.tmp", std::process::id()));
            let mut opts = fs::OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let mut file = opts.open(&tmp)?;
            let result = (|| {
                file.write_all(&data)?;
                file.write_all(blake3::hash(&data).as_bytes())?;
                drop(file);
                fs::rename(&tmp, s.dir.join(key))?;
                s.prune()
            })();
            if result.is_err() {
                let _ = fs::remove_file(tmp);
            }
            result
        })
        .await;
        if !matches!(result, Ok(Ok(()))) {
            eprintln!("disk cache write failed: {result:?}")
        }
    }
}
