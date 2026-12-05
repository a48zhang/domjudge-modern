use crate::FileSpec;
use anyhow::{Context, Result, ensure};
use bytes::Bytes;
use object_store::{ObjectStore, aws::AmazonS3Builder, path::Path as Key};
use sha2::{Digest, Sha256};
use std::{
    path::{Component, Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};
use tokio::{fs, sync::Mutex};

#[derive(Clone)]
pub struct Blobs {
    store: Arc<dyn ObjectStore>,
    prefix: String,
    cache: PathBuf,
    cache_budget: u64,
    trim_lock: Arc<Mutex<()>>,
}

impl Blobs {
    pub fn new(
        store: Arc<dyn ObjectStore>,
        prefix: String,
        cache: PathBuf,
        cache_budget: u64,
    ) -> Self {
        Self {
            store,
            prefix,
            cache,
            cache_budget,
            trim_lock: Arc::new(Mutex::new(())),
        }
    }

    pub fn from_env(cache: PathBuf, cache_budget: u64) -> Result<Self> {
        let mut builder = AmazonS3Builder::from_env()
            .with_bucket_name(std::env::var("DOJ_S3_BUCKET").context("DOJ_S3_BUCKET")?);
        if let Ok(region) = std::env::var("DOJ_S3_REGION") {
            builder = builder.with_region(region);
        }
        if let Ok(endpoint) = std::env::var("DOJ_S3_ENDPOINT") {
            let http = endpoint.starts_with("http://");
            builder = builder.with_endpoint(endpoint).with_allow_http(http);
        }
        Ok(Self::new(
            Arc::new(builder.build()?),
            std::env::var("DOJ_S3_PREFIX").unwrap_or_else(|_| "blobs/sha256".into()),
            cache,
            cache_budget,
        ))
    }

    fn key(&self, digest: &str) -> Result<Key> {
        ensure!(
            digest.len() == 64 && digest.bytes().all(|c| c.is_ascii_hexdigit()),
            "invalid SHA-256 digest"
        );
        let prefix = self.prefix.trim_matches('/');
        Ok(Key::from(if prefix.is_empty() {
            digest.to_owned()
        } else {
            format!("{prefix}/{digest}")
        }))
    }

    pub async fn get(&self, digest: &str) -> Result<Bytes> {
        let key = self.key(digest)?;
        let path = self.cache.join(digest);
        // Open before eviction can remove the name. Running sandboxes always use independent copies.
        if let Ok(mut file) = fs::File::open(&path).await {
            use tokio::io::AsyncReadExt;
            let mut bytes = Vec::new();
            if file.read_to_end(&mut bytes).await.is_ok() {
                let _ = file.into_std().await.set_modified(SystemTime::now());
                return Ok(bytes.into());
            }
        }
        let bytes = self.store.get(&key).await?.bytes().await?;
        ensure!(
            format!("{:x}", Sha256::digest(&bytes)).eq_ignore_ascii_case(digest),
            "blob digest mismatch"
        );
        if bytes.len() as u64 <= self.cache_budget {
            // An unavailable cache cannot invalidate an authenticated object-store read.
            let _ = self.cache_verified(&path, &bytes).await;
        }
        Ok(bytes)
    }

    async fn cache_verified(&self, path: &Path, bytes: &Bytes) -> Result<()> {
        let _guard = self.trim_lock.lock().await;
        fs::create_dir_all(&self.cache).await?;
        self.trim(path, self.cache_budget - bytes.len() as u64)
            .await?;
        let temp = tempfile::NamedTempFile::new_in(&self.cache)?;
        fs::write(temp.path(), bytes).await?;
        temp.persist(path)?;
        Ok(())
    }

    pub async fn put(&self, bytes: Bytes) -> Result<String> {
        let digest = format!("{:x}", Sha256::digest(&bytes));
        self.store.put(&self.key(&digest)?, bytes.into()).await?;
        Ok(digest)
    }

    pub async fn stage(&self, work: &Path, files: &[FileSpec]) -> Result<()> {
        self.stage_files(work, files, false).await
    }

    pub(crate) async fn stage_testcase_files(&self, work: &Path, files: &[FileSpec]) -> Result<()> {
        self.stage_files(work, files, true).await
    }

    async fn stage_files(&self, work: &Path, files: &[FileSpec], replace: bool) -> Result<()> {
        for f in files {
            let path = work.join(crate::archive::relative(&f.name)?);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).await?;
            }
            let bytes = self.get(&f.sha256).await?;
            if replace {
                match fs::remove_file(&path).await {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                }
            }
            let mut dest = fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&path)
                .await?;
            use tokio::io::AsyncWriteExt;
            dest.write_all(&bytes).await?;
            #[cfg(unix)]
            if f.executable {
                use std::os::unix::fs::PermissionsExt;
                dest.set_permissions(std::fs::Permissions::from_mode(0o755))
                    .await?;
            }
        }
        Ok(())
    }

    async fn trim(&self, replacing: &Path, budget: u64) -> Result<()> {
        let mut entries = fs::read_dir(&self.cache).await?;
        let mut entries_by_access = Vec::new();
        let mut total = 0u64;
        while let Some(entry) = entries.next_entry().await? {
            let name = entry.file_name();
            if name
                .to_str()
                .is_none_or(|s| s.len() != 64 || !s.bytes().all(|c| c.is_ascii_hexdigit()))
            {
                continue;
            }
            let path = entry.path();
            if path == replacing {
                continue;
            }
            let metadata = entry.metadata().await?;
            if metadata.is_file() {
                total += metadata.len();
                entries_by_access.push((
                    metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                    path,
                    metadata.len(),
                ));
            }
        }
        entries_by_access.sort_unstable_by_key(|x| x.0);
        for (_, path, len) in entries_by_access {
            if total <= budget {
                break;
            }
            fs::remove_file(path).await?;
            total -= len;
        }
        Ok(())
    }
}

pub(crate) fn basename(name: &str) -> Result<&Path> {
    let path = Path::new(name);
    let mut parts = path.components();
    ensure!(
        matches!(parts.next(), Some(Component::Normal(_)))
            && parts.next().is_none()
            && path.file_name().and_then(|p| p.to_str()) == Some(name),
        "expected a file basename"
    );
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use object_store::memory::InMemory;
    use tokio::io::AsyncReadExt;

    #[tokio::test]
    async fn cache_destination_rejection_keeps_verified_source_bytes() {
        let root = tempfile::tempdir().unwrap();
        let store = Arc::new(InMemory::new());
        let blobs = Blobs::new(store.clone(), "tests".into(), root.path().into(), 32);
        let source = Bytes::from_static(b"real input");
        let digest = blobs.put(source.clone()).await.unwrap();
        // A directory at the exact digest path blocks cache reads and the
        // atomic cache publication even when the test runs with root privileges.
        let blocked = root.path().join(&digest);
        fs::create_dir(&blocked).await.unwrap();
        assert_eq!(blobs.get(&digest).await.unwrap(), source);
        assert!(blocked.is_dir());

        let missing = "0".repeat(64);
        assert!(blobs.get(&missing).await.is_err());
        store
            .put(&blobs.key(&missing).unwrap(), source.into())
            .await
            .unwrap();
        assert_eq!(
            blobs.get(&missing).await.unwrap_err().to_string(),
            "blob digest mismatch"
        );
    }

    #[tokio::test]
    async fn eviction_reserves_space_without_invalidating_open_reads() {
        let root = tempfile::tempdir().unwrap();
        let blobs = Blobs::new(
            Arc::new(InMemory::new()),
            "tests".into(),
            root.path().into(),
            5,
        );
        let first = blobs.put(Bytes::from_static(b"first")).await.unwrap();
        let next = blobs.put(Bytes::from_static(b"after")).await.unwrap();
        let active = blobs.get(&first).await.unwrap();
        let mut opened = fs::File::open(root.path().join(&first)).await.unwrap();

        assert_eq!(
            blobs.get(&next).await.unwrap(),
            Bytes::from_static(b"after")
        );
        assert!(!root.path().join(first).exists());
        assert_eq!(fs::read(root.path().join(next)).await.unwrap(), b"after");
        assert_eq!(active, Bytes::from_static(b"first"));
        let mut held = Vec::new();
        opened.read_to_end(&mut held).await.unwrap();
        assert_eq!(held, b"first");
    }
}
