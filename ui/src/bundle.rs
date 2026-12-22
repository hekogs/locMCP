use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, Read},
    path::Path,
};
pub const VERSION: &str = "v0.0.23";
pub const FILES: [(&str, &str); 7] = [
    (
        "tunnel-client.exe",
        "c1a06b0ee0f6f5c50eef66069d97a1936188420717f20f9461e39d5f127932a4",
    ),
    (
        "cloudflared.exe",
        "53ebd0818d0e5aacb79efbfdb0072f8979ca402972d85ce5a23981e644cee65c",
    ),
    (
        "cloudflared-manifest.json",
        "04073cfbf4d2603f0054f80a4bef0aa5c07ca059fbe013ee4cbb35667a215164",
    ),
    (
        "LICENSE",
        "f4c1d7ba32ef5bcf5cf03e2eefec5825ebafedf50fa330a36700a49c605c1ef4",
    ),
    (
        "NOTICE",
        "1364c020d86ecf948b78b7c655175032068203d13aece70fb0bfe112d7802dc2",
    ),
    (
        "tunnel-client-v0.0.23-windows-amd64-licenses.txt",
        "31ee210aadb46dda61ecb4357cb0e74ee0b57c9975a8734bd0f0b946130cdfd6",
    ),
    (
        "tunnel-client-v0.0.23-windows-amd64.spdx.json",
        "da50bcec4a9a2de3bed1d74a5c70d3a60c72da71628f33efd2c167fd4ef0e094",
    ),
];
pub fn hash_reader(mut reader: impl Read) -> io::Result<String> {
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    Ok(format!("{:x}", hash.finalize()))
}
pub fn verify_file(path: &Path, expected: &str) -> io::Result<()> {
    let m = std::fs::symlink_metadata(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return Err(io::Error::other("Redirected bundle file"));
        }
    }
    if !m.is_file() || hash_reader(File::open(path)?)? != expected {
        return Err(io::Error::other("Bundle integrity check failed"));
    }
    Ok(())
}
