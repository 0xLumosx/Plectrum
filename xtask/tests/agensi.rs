use std::{
    fs,
    io::Write,
    process::{Command, Output},
};
use zip::{ZipWriter, write::SimpleFileOptions};

fn xtask(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(args)
        .output()
        .expect("run xtask")
}

fn checked(args: &[&str]) -> String {
    let output = xtask(args);
    assert!(
        output.status.success(),
        "{args:?}: {}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn deterministic_package_passes_the_agensi_verifier() {
    let directory = tempfile::tempdir().unwrap();
    let a = directory.path().join("a.zip");
    let b = directory.path().join("b.zip");
    let a_path = a.to_str().unwrap();
    checked(&["pack-agensi", "--out", a_path]);
    checked(&["pack-agensi", "--out", b.to_str().unwrap()]);
    assert_eq!(fs::read(&a).unwrap(), fs::read(b).unwrap());
    let verification = checked(&["verify-agensi", "--zip", a_path]);
    assert!(verification.contains("Agensi standalone:"));
    let adjacent_binary =
        std::path::Path::new(env!("CARGO_BIN_EXE_xtask")).with_file_name("plectrum");
    if adjacent_binary.is_file() {
        assert!(
            verification.contains("strict replay regression gate passed"),
            "{verification}"
        );
    }
}

#[test]
fn verifier_rejects_disallowed_archive_entries_and_content() {
    let directory = tempfile::tempdir().unwrap();
    let clean = directory.path().join("clean.zip");
    checked(&["pack-agensi", "--out", clean.to_str().unwrap()]);
    let mut original = zip::ZipArchive::new(fs::File::open(clean).unwrap()).unwrap();
    for (replacement, contents, expected) in [
        ("../escape.md", b"text".as_slice(), "unexpected ZIP entry"),
        ("/absolute.md", b"text".as_slice(), "unexpected ZIP entry"),
        (
            "SKILL.md",
            b"---\nname: ok\n---\n".as_slice(),
            "nonempty description",
        ),
        ("SKILL.md", b"\xff".as_slice(), "invalid UTF-8"),
        (
            "SKILL.md",
            b"brew install engine".as_slice(),
            "forbidden content",
        ),
        (
            "SKILL.md",
            b"Call eval (source)".as_slice(),
            "forbidden content",
        ),
    ] {
        let path = directory.path().join("removable-invalid.zip");
        let mut altered = ZipWriter::new(fs::File::create(&path).unwrap());
        for index in 0..original.len() {
            let mut entry = original.by_index(index).unwrap();
            if entry.name() == "SKILL.md" {
                altered
                    .start_file(replacement, SimpleFileOptions::default())
                    .unwrap();
                altered.write_all(contents).unwrap();
            } else {
                altered
                    .start_file(entry.name(), SimpleFileOptions::default())
                    .unwrap();
                std::io::copy(&mut entry, &mut altered).unwrap();
            }
        }
        altered.finish().unwrap();
        let output = xtask(&["verify-agensi", "--zip", path.to_str().unwrap()]);
        assert!(!output.status.success());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains(expected), "{error}");
    }
}
