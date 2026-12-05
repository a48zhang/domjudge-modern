use anyhow::{Context, Result, ensure};
use bytes::Bytes;
use std::{
    fs::{self, OpenOptions},
    io::{self, Cursor, Read},
    path::{Component, Path, PathBuf},
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

pub(crate) const TOOLCHAIN_DIR: &str = ".domjudge-compile";
const MAX_ENTRIES: usize = 10_000;
const MAX_BYTES: u64 = 128 * 1024 * 1024;

pub(crate) fn relative(name: &str) -> Result<&Path> {
    let path = Path::new(name);
    ensure!(
        !name.is_empty()
            && !name.contains(['\\', ':'])
            && path
                .components()
                .all(|component| matches!(component, Component::Normal(_)))
            && !name
                .split('/')
                .any(|part| part.is_empty() || part == "." || part == ".."),
        "invalid sandbox member path",
    );
    Ok(path)
}

pub(crate) async fn unpack(bytes: Bytes, dest: PathBuf, compiler: bool) -> Result<()> {
    tokio::task::spawn_blocking(move || -> Result<()> {
        let mut archive = ZipArchive::new(Cursor::new(bytes))?;
        ensure!(
            archive.len() <= MAX_ENTRIES,
            "too many sandbox archive entries"
        );
        let mut remaining = MAX_BYTES;
        for index in 0..archive.len() {
            let member = archive.by_index(index)?;
            let raw = member.name().trim_end_matches('/');
            let name = relative(raw)?;
            let mode = member.unix_mode().unwrap_or(0o644);
            ensure!(
                matches!(mode & 0o170000, 0 | 0o100000 | 0o040000),
                "non-regular sandbox archive member"
            );
            let out = dest.join(name);
            if member.is_dir() {
                fs::create_dir_all(&out)?;
                #[cfg(unix)]
                if compiler {
                    set_mode(&out, 0o777)?;
                }
                continue;
            }
            if let Some(parent) = out.parent() {
                fs::create_dir_all(parent)?;
            }
            ensure!(
                member.size() <= remaining,
                "sandbox archive expanded size limit"
            );
            let executable = mode & 0o111 != 0 || compiler && matches!(raw, "run" | "build");
            let mut file = OpenOptions::new().create_new(true).write(true).open(&out)?;
            let size = io::copy(&mut member.take(remaining + 1), &mut file)?;
            ensure!(size <= remaining, "sandbox archive expanded size limit");
            remaining -= size;
            #[cfg(unix)]
            set_mode(&out, if executable { 0o755 } else { 0o644 })?;
        }
        Ok(())
    })
    .await?
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

pub(crate) async fn package(work: PathBuf) -> Result<Bytes> {
    tokio::task::spawn_blocking(move || -> Result<Bytes> {
        let mut queue = vec![work.clone()];
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        let mut remaining = MAX_BYTES;
        let mut entries = 0;
        while let Some(dir) = queue.pop() {
            for item in fs::read_dir(dir)? {
                let item = item?;
                let target = item.path();
                let rel = target
                    .strip_prefix(&work)?
                    .to_str()
                    .context("non-UTF8 compiled artifact filename")?;
                let relpath = relative(rel)?;
                if relpath.starts_with(TOOLCHAIN_DIR) || relpath.starts_with(".domjudge") {
                    continue;
                }
                let kind = item.file_type()?;
                if kind.is_dir() {
                    queue.push(target);
                    continue;
                }
                ensure!(
                    kind.is_file(),
                    "compiled artifact contains a non-regular member"
                );
                entries += 1;
                ensure!(entries <= MAX_ENTRIES, "too many compiled artifact entries");
                let mut mode = 0o644;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    if item.metadata()?.permissions().mode() & 0o111 != 0 {
                        mode = 0o755;
                    }
                }
                ensure!(
                    item.metadata()?.len() <= remaining,
                    "compiled artifact expanded size limit"
                );
                zip.start_file(
                    rel,
                    SimpleFileOptions::default()
                        .unix_permissions(mode)
                        .compression_method(zip::CompressionMethod::Deflated),
                )?;
                let bytes = io::copy(&mut fs::File::open(&target)?.take(remaining + 1), &mut zip)?;
                ensure!(bytes <= remaining, "compiled artifact expanded size limit");
                remaining -= bytes;
            }
        }
        Ok(zip.finish()?.into_inner().into())
    })
    .await?
}
