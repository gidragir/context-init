//! Canonical extension and manifest classifier for `scan`, `scope`, and `detector` (D9, S5).

use std::io::Read;
use std::path::Path;

use crate::analysis::detector::CODE_EXTENSIONS;
use crate::analysis::pack::is_secret_path;

const TEMPLATE_WRAPPERS: &[&str] = &["tmpl", "j2", "jinja", "jinja2", "gotmpl", "in", "example"];

/// Returns the canonical extension or manifest key for a file path.
///
/// 1. Standard manifests with version/flavor suffixes:
///    - `Dockerfile`, `Dockerfile.*`, `Containerfile`, `Containerfile.*` -> `"dockerfile"`
///    - `Makefile`, `Makefile.*`, `GNUmakefile`, `GNUmakefile.*` -> `"makefile"`
///    - `Justfile`, `justfile`, `Justfile.*`, `justfile.*`, `*.just` -> `"just"`
///    - `CMakeLists.txt` -> `"cmake"`
///    - `Modelfile`, `Modelfile.*` -> `"modelfile"`
/// 2. Compound template suffixes (e.g. `*.yaml.j2`, `*.toml.tmpl`):
///    - If `<inner>` is in [`CODE_EXTENSIONS`], returns `"<inner>.<wrapper>"`.
///    - Otherwise returns `"<wrapper>"`.
/// 3. Normal files:
///    - Lowercase last extension, or `None` if extensionless.
pub fn canonical_file_ext(rel_path: &str) -> Option<String> {
    let path = Path::new(rel_path);
    let file_name = path.file_name()?.to_str()?;
    let name_lower = file_name.to_ascii_lowercase();

    // 1. Manifests
    if name_lower == "dockerfile"
        || name_lower.starts_with("dockerfile.")
        || name_lower == "containerfile"
        || name_lower.starts_with("containerfile.")
    {
        return Some("dockerfile".to_string());
    }
    if name_lower == "makefile"
        || name_lower.starts_with("makefile.")
        || name_lower == "gnumakefile"
        || name_lower.starts_with("gnumakefile.")
    {
        return Some("makefile".to_string());
    }
    if name_lower == "justfile"
        || name_lower.starts_with("justfile.")
        || name_lower.ends_with(".just")
    {
        return Some("just".to_string());
    }
    if name_lower == "cmakelists.txt" {
        return Some("cmake".to_string());
    }
    if name_lower == "modelfile" || name_lower.starts_with("modelfile.") {
        return Some("modelfile".to_string());
    }

    // 2. Compound templates (<stem>.<inner>.<wrapper>)
    let parts: Vec<&str> = file_name.split('.').collect();
    if parts.len() >= 3 {
        let wrapper = parts.last()?.to_ascii_lowercase();
        let inner = parts[parts.len() - 2].to_ascii_lowercase();
        if TEMPLATE_WRAPPERS.contains(&wrapper.as_str()) {
            if CODE_EXTENSIONS.contains(&inner.as_str()) {
                return Some(format!("{inner}.{wrapper}"));
            }
            return Some(wrapper);
        }
    }

    // 3. Normal extension
    path.extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
}

/// Bytes of a file without an extension that may be read to find its shebang.
pub const SHEBANG_HEAD_BYTES: usize = 256;

/// The extension of the language named by the shebang line at the start of `head` (at most
/// [`SHEBANG_HEAD_BYTES`] of it are looked at); `None` without one or for an interpreter
/// that is not code here, or with a NUL byte among them (a binary behind a shebang, such as a
/// zipapp).
pub fn shebang_ext(head: &[u8]) -> Option<&'static str> {
    let head = &head[..head.len().min(SHEBANG_HEAD_BYTES)];
    if head.contains(&0) {
        return None;
    }
    let line = head.strip_prefix(b"#!")?.split(|b| *b == b'\n').next()?;
    let mut words = std::str::from_utf8(line).ok()?.split_ascii_whitespace();
    let base = |word: &str| word.rsplit('/').next().unwrap_or_default().to_string();
    let mut program = base(words.next()?);
    if program == "env" {
        // Flags and `VAR=value` come before the program; `-Sname` holds it.
        program = words
            .map(|w| w.strip_prefix("-S").unwrap_or(w))
            .find(|w| !w.is_empty() && !w.starts_with('-') && !w.contains('='))
            .map(base)?;
    }
    Some(match program.as_str() {
        "python" | "python3" => "py",
        "bash" => "bash",
        "sh" | "dash" | "ash" => "sh",
        "zsh" => "zsh",
        "fish" => "fish",
        "node" | "nodejs" | "bun" => "js",
        "deno" | "tsx" | "ts-node" => "ts",
        "nu" => "nu",
        "lua" => "lua",
        "pwsh" => "ps1",
        other => {
            let minor = other.strip_prefix("python3.")?;
            if minor.is_empty() || !minor.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            "py"
        }
    })
}

/// [`shebang_ext`] of the file at `path`: a secret file holds values, not code, so its shebang
/// does not count.
pub(crate) fn script_ext(path: &Path, head: &[u8]) -> Option<&'static str> {
    shebang_ext(head).filter(|_| !is_secret_path(&path.to_string_lossy()))
}

/// The extension that names the language of a file whose `content` is at hand: the one in
/// `path` as written, else the one its shebang stands for, else empty.
pub fn lang_ext_of_content(path: &Path, content: &str) -> String {
    match path.extension() {
        Some(ext) => ext.to_str().unwrap_or_default().to_string(),
        None => script_ext(path, content.as_bytes())
            .unwrap_or_default()
            .to_string(),
    }
}

/// [`lang_ext_of_content`] for a file on disk: a name with an extension answers by itself,
/// otherwise the first [`SHEBANG_HEAD_BYTES`] are read. `None` without a language.
pub fn lang_ext(full_path: &Path) -> Option<String> {
    if let Some(ext) = full_path.extension() {
        return ext.to_str().map(str::to_string);
    }
    // Opening a FIFO or a device could block or never end.
    if !std::fs::metadata(full_path).ok()?.is_file() {
        return None;
    }
    let mut head = Vec::with_capacity(SHEBANG_HEAD_BYTES);
    std::fs::File::open(full_path)
        .ok()?
        .take(SHEBANG_HEAD_BYTES as u64)
        .read_to_end(&mut head)
        .ok()?;
    script_ext(full_path, &head).map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::detector::SOURCE_CODE_EXTENSIONS;

    #[test]
    fn test_canonical_file_ext_manifests_and_templates() {
        assert_eq!(
            canonical_file_ext("Dockerfile.prod"),
            Some("dockerfile".to_string())
        );
        assert_eq!(
            canonical_file_ext("deploy/Containerfile.v1"),
            Some("dockerfile".to_string())
        );
        assert_eq!(
            canonical_file_ext("Modelfile.qwen2.5-ctx64k"),
            Some("modelfile".to_string())
        );
        assert_eq!(
            canonical_file_ext("deploy/config.yaml.j2"),
            Some("yaml.j2".to_string())
        );
        assert_eq!(
            canonical_file_ext("configs/app.toml.tmpl"),
            Some("toml.tmpl".to_string())
        );
        assert_eq!(
            canonical_file_ext("notes.unknown.tmpl"),
            Some("tmpl".to_string())
        );
        assert_eq!(canonical_file_ext("LICENSE"), None);
        assert_eq!(
            canonical_file_ext("Makefile.dist"),
            Some("makefile".to_string())
        );
        assert_eq!(
            canonical_file_ext("CMakeLists.txt"),
            Some("cmake".to_string())
        );
    }

    #[test]
    fn shebang_names_the_language() {
        for (head, ext) in [
            ("#!/usr/bin/python\n", "py"),
            ("#!/usr/bin/env python3\n", "py"),
            ("#!/usr/bin/python3.12\n", "py"),
            ("#!/bin/bash\n", "bash"),
            ("#!/bin/sh\n", "sh"),
            ("#! /bin/sh -e\n", "sh"),
            ("#!/bin/dash\n", "sh"),
            ("#!/bin/ash", "sh"),
            ("#!/usr/bin/env zsh\n", "zsh"),
            ("#!/usr/bin/env fish\n", "fish"),
            ("#!/usr/bin/env node\n", "js"),
            ("#!/usr/bin/nodejs\n", "js"),
            ("#!/usr/bin/env bun\n", "js"),
            ("#!/usr/bin/env -S deno run --allow-read\n", "ts"),
            ("#!/usr/bin/env tsx\n", "ts"),
            ("#!/usr/bin/env ts-node\n", "ts"),
            ("#!/usr/bin/env nu\n", "nu"),
            ("#!/usr/bin/lua\n", "lua"),
            ("#!/usr/bin/env pwsh\n", "ps1"),
            ("#!/usr/bin/env -S python3 -u\n", "py"),
            ("#!/usr/bin/env -Spython3 -u\n", "py"),
            ("#!/usr/bin/env VAR=1 bash\n", "bash"),
            ("#!/bin/bash\r\necho\r\n", "bash"),
        ] {
            assert_eq!(shebang_ext(head.as_bytes()), Some(ext), "{head:?}");
            assert!(SOURCE_CODE_EXTENSIONS.contains(&ext), "{ext}");
        }
        for head in [
            &b""[..],
            b"#!",
            b"#!\n/bin/sh\n",
            b"MIT License\n",
            b"\xef\xbb\xbf#!/bin/sh\n",
            b" #!/bin/sh\n",
            b"#!/usr/bin/env -S uv run --script\n",
            b"#!/usr/bin/perl\n",
            b"#!/usr/bin/env ruby\n",
            b"#!/usr/bin/make -f\n",
            b"#!/usr/bin/python3.x\n",
            b"#!/usr/bin/env\n",
            b"\x7fELF\x02\x01\x00\x00",
            b"#!/bin/\xff\xfe\n",
            b"#!/usr/bin/env python3\nPK\x03\x04\x14\0",
        ] {
            assert_eq!(shebang_ext(head), None, "{head:?}");
        }
    }

    #[test]
    fn name_extension_wins_over_content() {
        let script = "#!/bin/sh\n";
        assert_eq!(lang_ext_of_content(Path::new("bin/tool"), script), "sh");
        assert_eq!(lang_ext_of_content(Path::new("a.txt"), script), "txt");
        assert_eq!(lang_ext_of_content(Path::new("A.PY"), script), "PY");
        assert_eq!(lang_ext_of_content(Path::new("LICENSE"), "MIT\n"), "");

        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str| {
            std::fs::write(dir.path().join(name), script).unwrap();
            dir.path().join(name)
        };
        assert_eq!(lang_ext(&write("tool")), Some("sh".to_string()));
        assert_eq!(lang_ext(&write("a.txt")), Some("txt".to_string()));
        // A name with an extension needs no file.
        assert_eq!(
            lang_ext(Path::new("/nonexistent/x.rs")),
            Some("rs".to_string())
        );
        assert_eq!(lang_ext(&dir.path().join("missing")), None);
        assert_eq!(lang_ext(dir.path().join(".").as_path()), None);
    }

    #[cfg(unix)]
    #[test]
    fn special_files_are_not_opened() {
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("pipe");
        let made = std::process::Command::new("mkfifo").arg(&fifo).status();
        assert!(made.unwrap().success());
        // Opening a FIFO without a writer would block forever.
        assert_eq!(lang_ext(&fifo), None);
    }
}
