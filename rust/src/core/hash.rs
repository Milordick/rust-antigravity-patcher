//! Fast SHA-256 checksum calculation for targets and backups.

use std::fmt::Write as _;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use sha2::{Digest, Sha256};

use crate::core::cache::{get_hash_cached, put_hash_cached};

/// Computes SHA-256 hex digest for a file using a 1 MiB streaming buffer.
pub fn file_sha256(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1024 * 1024];

    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => hasher.update(&buffer[..n]),
            Err(ref e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        }
    }

    let result = hasher.finalize();
    let mut hex_str = String::with_capacity(64);
    for byte in result {
        let _ = write!(hex_str, "{:02x}", byte);
    }
    Some(hex_str)
}

/// Returns a cached SHA-256 only (never blocks on hashing a large file).
pub fn file_sha256_if_cached(path: &Path) -> Option<String> {
    get_hash_cached(path)
}

/// Cached SHA-256: keyed by path + size + mtime, persisted in the scan cache
/// so repeated launches and TUI refreshes do not re-hash 250–350 MB binaries.
/// On a cache miss this computes the hash synchronously.
pub fn file_sha256_cached(path: &Path) -> Option<String> {
    if let Some(h) = get_hash_cached(path) {
        return Some(h);
    }
    let h = file_sha256(path)?;
    put_hash_cached(path, &h);
    Some(h)
}

/// Truncates a hex hash to standard short representation: `12345678...abcdef01` (8 + 8 chars).
pub fn format_short_hash(hash: &str) -> String {
    if hash.len() > 16 {
        format!("{}...{}", &hash[..8], &hash[hash.len() - 8..])
    } else {
        hash.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Write;

    #[test]
    fn test_sha256_calculation() {
        let tmp_path = std::env::temp_dir().join(format!("test_sha256_{}.tmp", std::process::id()));
        {
            let mut f = fs::File::create(&tmp_path).unwrap();
            f.write_all(b"Agyptch v1.5.0").unwrap();
        }

        let hash = file_sha256(&tmp_path).expect("hash calculation failed");
        let _ = fs::remove_file(&tmp_path);

        assert_eq!(hash.len(), 64);
        let short = format_short_hash(&hash);
        assert!(short.contains("..."));
    }

    #[test]
    fn test_cached_sha256_invalidates_on_change() {
        let tmp_path =
            std::env::temp_dir().join(format!("test_sha256_cache_{}.tmp", std::process::id()));
        fs::write(&tmp_path, b"first version").unwrap();
        let h1 = file_sha256_cached(&tmp_path).expect("cached hash failed");
        let h2 = file_sha256_cached(&tmp_path).expect("cached hash failed");
        assert_eq!(h1, h2);

        // Different size => different cache key => must recompute.
        fs::write(&tmp_path, b"second version with different length").unwrap();
        let h3 = file_sha256_cached(&tmp_path).expect("cached hash failed");
        assert_ne!(h1, h3);

        let _ = fs::remove_file(&tmp_path);
    }
}
