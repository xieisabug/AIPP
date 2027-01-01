use super::install_bun_archive;
use std::io::{Cursor, Write};

const NAME: &str = if cfg!(windows) { "bun.exe" } else { "bun" };

fn archive(entries: &[&str]) -> Cursor<Vec<u8>> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for path in entries {
        zip.start_file(*path, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(b"new bun").unwrap();
    }
    zip.finish().unwrap()
}

#[test]
fn test_bun_archive_installs_only_binary_and_replaces_previous_version() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    install_bun_archive(archive(&[NAME]), &bin).unwrap();
    std::fs::write(bin.join(NAME), b"old").unwrap();
    install_bun_archive(archive(&["other", &format!("bun-platform/{NAME}")]), &bin).unwrap();
    assert_eq!(std::fs::read(bin.join(NAME)).unwrap(), b"new bun");
    assert_eq!(std::fs::read_dir(&bin).unwrap().count(), 1);
}

#[test]
fn test_bun_archive_rejects_invalid_or_ambiguous_entries_without_overwriting() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join(NAME);
    std::fs::write(&target, b"original").unwrap();
    for data in [
        archive(&["other"]),
        archive(&[&format!("../{NAME}")]),
        archive(&[NAME, &format!("other/{NAME}")]),
        Cursor::new(vec![0, 1]),
    ] {
        assert!(install_bun_archive(data, dir.path()).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"original");
    }
}
