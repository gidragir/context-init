//! Content fingerprint of the crate sources, computed by `build.rs`; tests include it too.

use std::fs;
use std::io;
use std::path::Path;

fn collect(dir: &Path, prefix: &str, out: &mut Vec<(String, Vec<u8>)>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
        let path = entry.path();
        if path.is_dir() {
            collect(&path, &format!("{name}/"), out)?;
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push((name, fs::read(&path)?));
        }
    }
    Ok(())
}

/// FNV-1a 64: unlike the std hasher, the same on every toolchain.
fn mix(hash: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(hash, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Hex digest of the `.rs` files under `dir`: paths relative to it with `/` separators and
/// contents with LF line ends, in path order.
pub(crate) fn sources_fingerprint(dir: &Path) -> io::Result<String> {
    let mut files = Vec::new();
    collect(dir, "", &mut files)?;
    files.sort();
    let mut hash = 0xcbf2_9ce4_8422_2325;
    for (name, mut content) in files {
        let mut previous = 0;
        // Back to front, so `previous` is the byte that follows.
        content.reverse();
        content.retain(|&b| {
            let keep = !(b == b'\r' && previous == b'\n');
            previous = b;
            keep
        });
        for part in [name.as_bytes(), &content] {
            hash = mix(mix(hash, &(part.len() as u64).to_le_bytes()), part);
        }
    }
    Ok(format!("{hash:016x}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(files: &[(&str, &str)]) -> String {
        let dir = tempfile::tempdir().unwrap();
        for (name, content) in files {
            let path = dir.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
        sources_fingerprint(dir.path()).unwrap()
    }

    #[test]
    fn follows_paths_and_contents_but_not_line_ends() {
        let base = of(&[("a.rs", "x\ny\n"), ("m/b.rs", "z\n")]);
        assert_eq!(base, of(&[("m/b.rs", "z\r\n"), ("a.rs", "x\r\ny\r\n")]));
        assert_eq!(
            base,
            of(&[("a.rs", "x\ny\n"), ("m/b.rs", "z\n"), ("n.md", "")])
        );
        for other in [
            [("a.rs", "x\ny \n"), ("m/b.rs", "z\n")],
            [("a.rs", "x\ny\n"), ("m/c.rs", "z\n")],
            [("a.rs", "x\ry\n"), ("m/b.rs", "z\n")],
        ] {
            assert_ne!(base, of(&other), "{other:?}");
        }
    }

    #[test]
    fn the_build_stamp_is_the_one_of_the_current_sources() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        assert_eq!(
            sources_fingerprint(&src).unwrap(),
            env!("CONTEXT_INIT_SOURCE_FINGERPRINT")
        );
    }
}
