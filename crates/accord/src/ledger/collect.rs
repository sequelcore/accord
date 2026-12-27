//! Each of the 256 shards owns an equal share of the user cache.
use std::fs;
use std::path::Path;

pub(super) const LIMIT: u64 = (1 << 30) / 256;

/// Only a check that published new entries walks a shard. A busy collector
/// or an I/O error defers cleanup until the next write.
pub(super) fn trim(dir: &Path, limit: u64) -> std::io::Result<()> {
    #[cfg(not(target_arch = "wasm32"))]
    crate::local::check(dir, true)?;
    let mut files = Vec::new();
    let mut total = 0u64;
    for entry in fs::read_dir(dir)?.flatten() {
        let name = entry.file_name();
        let Some(key) = name.to_str().and_then(|n| n.strip_suffix(".json")) else {
            continue;
        };
        if key.len() != 64
            || !key.bytes().all(|b| b.is_ascii_hexdigit())
            || dir.file_name() != Some(std::ffi::OsStr::new(&key[..2]))
        {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        // Small outcomes still cost a directory entry and a filesystem
        // allocation. Bound the number of files the next scan must visit.
        let cost = meta.len().max(4096);
        total = total.saturating_add(cost);
        files.push((meta.modified()?, entry.path(), cost));
    }
    if total > limit {
        // Most new shards contain only one small entry. Create the lock
        // only when eviction is actually needed.
        let lock = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join("gc.lock"))?;
        lock.try_lock()?;
        files.sort_unstable();
        for (_, path, len) in files {
            match fs::remove_file(path) {
                Ok(()) => total -= len,
                // Another collector may have removed it since our scan.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => total -= len,
                Err(_) => continue,
            }
            if total <= limit {
                break;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_collects_owned_entries_when_lock_is_free() {
        let dir = std::env::temp_dir()
            .join(format!("accord-gc-{}", std::process::id()))
            .join("ab");
        crate::local::directory(&dir).unwrap();
        for n in 0..3 {
            std::fs::write(dir.join(format!("ab{n:062x}.json")), [0; 8]).unwrap();
        }
        std::fs::write(dir.join("other.json"), [0; 16]).unwrap();
        super::trim(&dir, super::LIMIT).unwrap();
        assert!(!dir.join("gc.lock").exists());
        let lock = std::fs::File::create(dir.join("gc.lock")).unwrap();
        lock.try_lock().unwrap();
        assert!(super::trim(&dir, 4096).is_err());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 5);
        drop(lock);
        super::trim(&dir, 4096).unwrap();
        assert!(dir.join("other.json").exists());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 3);
        std::fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }
}
