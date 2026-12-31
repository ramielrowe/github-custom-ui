//! Finds and unpacks single files in a zip archive, and reads only the parts of it that this needs.
//! Archives come from what runs on GitHub, so nothing that they say about themselves is trusted.

use flate2::read::DeflateDecoder;
use rawzip::{
    CompressionMethod, RECOMMENDED_BUFFER_SIZE, ReaderAt, ZipArchive, ZipFileHeaderRecord,
};
use std::io::Read;

/// The end of an archive says where its list of files is, and only a comment of at most 64 KB can
/// come after that.
const LONGEST_END: u64 = 66 * 1024;

/// How long the names in a list can be together, in bytes. One name can have 64 KB.
const LONGEST_NAMES: usize = 2 * 1024 * 1024;

#[derive(Debug, PartialEq)]
pub struct File {
    pub path: String,
    pub size: u64,
}

#[derive(Debug, PartialEq)]
pub enum Problem {
    /// It is not a whole zip archive, or it could not be read.
    Damaged,
    /// The file is encrypted, or packed in a way that is rare in zip archives.
    Unsupported,
    NoSuchFile,
    TooLarge,
}

impl From<rawzip::Error> for Problem {
    fn from(_: rawzip::Error) -> Self {
        Self::Damaged
    }
}

/// Passes on the archive's files until one of them gives an answer.
fn find<R: ReaderAt, T>(
    archive: &ZipArchive<R>,
    mut check: impl FnMut(&ZipFileHeaderRecord) -> Option<T>,
) -> Result<Option<T>, Problem> {
    let mut buffer = vec![0; RECOMMENDED_BUFFER_SIZE];
    let mut entries = archive.entries(&mut buffer);
    while let Some(entry) = entries.next_entry()? {
        if entry.is_dir() {
            continue;
        }
        if let Some(found) = check(&entry) {
            return Ok(Some(found));
        }
    }
    Ok(None)
}

fn open<R: ReaderAt>(reader: R, size: u64) -> Result<ZipArchive<R>, Problem> {
    let mut buffer = vec![0; RECOMMENDED_BUFFER_SIZE];
    let locator = ZipArchive::with_max_search_space(LONGEST_END);
    locator.locate_in_reader(reader, &mut buffer, size).map_err(|(_, error)| error.into())
}

/// Lists the first `most` files, or fewer if their names are very long, and says whether there are
/// more. Leaves out names that are not text.
pub fn list(reader: impl ReaderAt, size: u64, most: usize) -> Result<(Vec<File>, bool), Problem> {
    let mut files = Vec::new();
    let mut names = 0;
    let more = find(&open(reader, size)?, |entry| {
        let path = str::from_utf8(entry.file_path().as_ref()).ok()?.to_owned();
        names += path.len();
        if files.len() == most || names > LONGEST_NAMES {
            return Some(());
        }
        files.push(File { path, size: entry.uncompressed_size_hint() });
        None
    })?;
    Ok((files, more.is_some()))
}

/// Unpacks one file of at most `most` bytes.
pub fn read(reader: impl ReaderAt, size: u64, path: &str, most: u64) -> Result<Vec<u8>, Problem> {
    let archive = open(reader, size)?;
    let (place, method, encrypted, size) = find(&archive, |entry| {
        (entry.file_path().as_ref() == path.as_bytes()).then(|| {
            let encrypted = entry.flags().is_encrypted();
            let size = entry.uncompressed_size_hint();
            (entry.wayfinder(), entry.compression_method(), encrypted, size)
        })
    })?
    .ok_or(Problem::NoSuchFile)?;
    if encrypted {
        return Err(Problem::Unsupported);
    }
    if size > most {
        return Err(Problem::TooLarge);
    }
    let entry = archive.get_entry(place)?;
    let unpacker: Box<dyn Read + '_> = match method {
        CompressionMethod::STORE => Box::new(entry.reader()),
        CompressionMethod::DEFLATE => Box::new(DeflateDecoder::new(entry.reader())),
        _ => return Err(Problem::Unsupported),
    };
    let mut bytes = Vec::new();
    // Counts what really comes out, because the archive can claim a smaller size.
    let result = entry.verifying_reader(unpacker).take(most + 1).read_to_end(&mut bytes);
    if bytes.len() as u64 > most {
        return Err(Problem::TooLarge);
    }
    result.map_err(|_| Problem::Damaged)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::DeflateEncoder};
    use rawzip::ZipArchiveWriter;
    use std::io::Write;

    fn pack(files: &[(&str, &[u8])], method: CompressionMethod, encrypted: bool) -> Vec<u8> {
        let mut archive = ZipArchiveWriter::new(Vec::new());
        archive.new_dir("details/").create().unwrap();
        for (path, content) in files {
            let file = archive.new_file(path).compression_method(method).encrypted(encrypted);
            let (mut entry, config) = file.start().unwrap();
            let descriptor = if method == CompressionMethod::DEFLATE {
                let mut writer =
                    config.wrap(DeflateEncoder::new(&mut entry, Compression::default()));
                writer.write_all(content).unwrap();
                let (encoder, descriptor) = writer.finish().unwrap();
                encoder.finish().unwrap();
                descriptor
            } else {
                let mut writer = config.wrap(&mut entry);
                writer.write_all(content).unwrap();
                writer.finish().unwrap().1
            };
            entry.finish(descriptor).unwrap();
        }
        archive.finish().unwrap()
    }

    fn read_from(archive: &[u8], path: &str, most: u64) -> Result<Vec<u8>, Problem> {
        read(archive, archive.len() as u64, path, most)
    }

    #[test]
    fn files_come_out_as_they_went_in() {
        for method in [CompressionMethod::STORE, CompressionMethod::DEFLATE] {
            let archive = pack(&[("a.json", b"{}"), ("details/ä b.txt", b"hello")], method, false);
            assert_eq!(read_from(&archive, "a.json", 100).unwrap(), b"{}");
            assert_eq!(read_from(&archive, "details/ä b.txt", 100).unwrap(), b"hello");
            for missing in ["b.json", "details/", "/a.json", "../a.json", "A.json", ""] {
                assert_eq!(read_from(&archive, missing, 100), Err(Problem::NoSuchFile));
            }
            let size = archive.len() as u64;
            let (files, more) = list(&archive[..], size, 2).unwrap();
            assert_eq!(files[1], File { path: "details/ä b.txt".into(), size: 5 });
            assert_eq!((files.len(), more), (2, false));
            let (files, more) = list(&archive[..], size, 1).unwrap();
            assert_eq!((files.len(), more), (1, true));
        }
    }

    #[test]
    fn a_file_has_to_fit() {
        let zeros = vec![0; 5_000_000];
        let mut archive = pack(&[("zeros", &zeros)], CompressionMethod::DEFLATE, false);
        assert!(archive.len() < 10_000);
        assert_eq!(read_from(&archive, "zeros", 5_000_000).unwrap(), zeros);
        assert_eq!(read_from(&archive, "zeros", 4_999_999), Err(Problem::TooLarge));

        // It claims to be small.
        let claim = 5_000_000_u32.to_le_bytes();
        for start in 0..archive.len() - 4 {
            if archive[start..start + 4] == claim {
                archive[start..start + 4].copy_from_slice(&9_u32.to_le_bytes());
            }
        }
        assert_eq!(list(&archive[..], archive.len() as u64, 9).unwrap().0[0].size, 9);
        assert!(read_from(&archive, "zeros", 1000).is_err());
    }

    #[test]
    fn archives_with_very_many_files_work() {
        // From 65,535 files on, an archive needs the newer format, which is also for large ones.
        let paths: Vec<_> = (0..66_000).map(|number| format!("details/{number}.json")).collect();
        let files: Vec<_> = paths.iter().map(|path| (&**path, path.as_bytes())).collect();
        let archive = pack(&files, CompressionMethod::STORE, false);
        assert_eq!(read_from(&archive, "details/65999.json", 100).unwrap(), b"details/65999.json");
        let (files, more) = list(&archive[..], archive.len() as u64, 20_000).unwrap();
        assert_eq!((files.len(), more), (20_000, true));
    }

    #[test]
    fn very_long_names_do_not_make_a_huge_list() {
        let paths: Vec<_> = (0..100).map(|_| "\u{1}".repeat(65_000)).collect();
        let files: Vec<_> = paths.iter().map(|path| (&**path, &b""[..])).collect();
        let archive = pack(&files, CompressionMethod::STORE, false);
        let (files, more) = list(&archive[..], archive.len() as u64, 20_000).unwrap();
        assert_eq!((files.len(), more), (32, true));
    }

    #[test]
    fn nothing_breaks_on_a_bad_archive() {
        let good = pack(&[("a.txt", b"some text")], CompressionMethod::STORE, false);
        for bad in [&b""[..], b"PK", b"{}", &[0; 100_000], &good[..good.len() - 30]] {
            assert_eq!(read_from(bad, "a.txt", 100), Err(Problem::Damaged));
            assert_eq!(list(bad, bad.len() as u64, 9), Err(Problem::Damaged));
        }
        // Whatever is changed, there is an answer, and never the wrong content.
        for index in 0..good.len() {
            for flip in [0x01, 0x80, 0xff] {
                let mut bad = good.clone();
                bad[index] ^= flip;
                if let Ok(content) = read_from(&bad, "a.txt", 100) {
                    assert_eq!(content, b"some text", "{index}");
                }
                let _ = list(&bad[..], bad.len() as u64, 9);
            }
        }
        let secret = pack(&[("a.txt", b"some text")], CompressionMethod::STORE, true);
        assert_eq!(read_from(&secret, "a.txt", 100), Err(Problem::Unsupported));
        let rare = pack(&[("a.txt", b"some text")], CompressionMethod::ZSTD, false);
        assert_eq!(read_from(&rare, "a.txt", 100), Err(Problem::Unsupported));
    }
}
