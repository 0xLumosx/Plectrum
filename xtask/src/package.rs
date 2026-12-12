use anyhow::{Context, Result, ensure};
use regex::Regex;
use sha2::{Digest, Sha256};
use std::{
    fmt::Write as _,
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
    sync::LazyLock,
};
use tempfile::NamedTempFile;
use yaml_rust2::YamlLoader;
use zip::{CompressionMethod, DateTime, ZipArchive, ZipWriter, write::SimpleFileOptions};

pub const SCRIPT: &str = "scripts/audit_evidence.py";
const FILES: [&str; 5] = [
    "SKILL.md",
    "references/evidence-and-contracts.md",
    "references/triage-playbooks.md",
    SCRIPT,
    "templates/diagnostic-audit-report.md",
];
const SCRIPT_LIMIT: usize = 20_000;

static FORBIDDEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)[a-z][a-z0-9+.-]*://|github\.com|agensi\.io|",
        r"\b(?:pip3?|cargo|brew)\s+install\b",
    ))
    .unwrap()
});

static FORBIDDEN_PYTHON: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)",
        r"\b(?:urllib|http|socket|requests|pip|eval|exec)\b|\bshell\s*=\s*true\b",
    ))
    .unwrap()
});

fn check_text(name: &str, bytes: &[u8]) -> Result<()> {
    let content = std::str::from_utf8(bytes).with_context(|| format!("{name}: invalid UTF-8"))?;
    ensure!(
        !content
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t')),
        "{name}: binary control character"
    );
    let forbidden = FORBIDDEN.find(content).or_else(|| {
        if name.ends_with(".py") {
            FORBIDDEN_PYTHON.find(content)
        } else {
            None
        }
    });
    if let Some(found) = forbidden {
        anyhow::bail!("{name}: forbidden content {:?}", found.as_str());
    }
    if name == SCRIPT {
        ensure!(
            bytes.len() < SCRIPT_LIMIT,
            "{name}: must be smaller than {SCRIPT_LIMIT} bytes"
        );
    }
    if name == "SKILL.md" {
        let mut lines = content.lines();
        ensure!(lines.next() == Some("---"), "SKILL.md: missing frontmatter");
        let mut yaml = String::new();
        loop {
            match lines.next().context("SKILL.md: unclosed frontmatter")? {
                "---" => break,
                line => writeln!(yaml, "{line}")?,
            }
        }
        let documents =
            YamlLoader::load_from_str(&yaml).context("SKILL.md: invalid frontmatter")?;
        ensure!(
            documents.len() == 1,
            "SKILL.md: expected one frontmatter document"
        );
        for key in ["name", "description"] {
            ensure!(
                documents[0][key]
                    .as_str()
                    .is_some_and(|text| !text.trim().is_empty()),
                "SKILL.md: expected a nonempty {key}"
            );
        }
    }
    Ok(())
}

pub fn pack(source: &Path, out: &Path) -> Result<()> {
    let parent = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let mut temporary = NamedTempFile::new_in(parent)?;
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Stored)
        .last_modified_time(DateTime::default())
        .unix_permissions(0o644);
    let mut zip = ZipWriter::new(temporary.as_file_mut());
    for name in FILES {
        let bytes = fs::read(source.join(name)).with_context(|| format!("read {name}"))?;
        check_text(name, &bytes)?;
        zip.start_file(name, options)?;
        zip.write_all(&bytes)?;
        println!("{name}  {} bytes", bytes.len());
    }
    let file = zip.finish()?;
    match_luthier_zip_headers(file)?;
    file.rewind()?;
    let mut hash = Sha256::new();
    io::copy(file, &mut hash)?;
    temporary.persist(out)?;
    println!("{:x}  {}", hash.finalize(), out.display());
    Ok(())
}

fn match_luthier_zip_headers(file: &mut File) -> Result<()> {
    let mut archive = ZipArchive::new(file)?;
    let mut headers = Vec::with_capacity(archive.len());
    for index in 0..archive.len() {
        let entry = archive.by_index_raw(index)?;
        headers.push((entry.header_start(), entry.central_header_start()));
    }
    let file = archive.into_inner();
    // Luthier's Python ZipInfo uses ZIP 2.0 and a Unix creator.
    for (local, central) in headers {
        file.seek(SeekFrom::Start(local + 4))?;
        file.write_all(&[20, 0])?;
        file.seek(SeekFrom::Start(central + 4))?;
        file.write_all(&[20, 3, 20, 0])?;
    }
    Ok(())
}

pub fn unpack(path: &Path, destination: &Path) -> Result<()> {
    let mut headers = File::open(path)?;
    let mut zip = ZipArchive::new(File::open(path)?)?;
    ensure!(
        zip.len() == FILES.len(),
        "expected exactly five ZIP entries"
    );
    let mut central_offset = zip.central_directory_start();
    // The ZIP reader coalesces duplicate names. Walk the physical central headers
    // so a duplicate cannot disappear from the whitelist check.
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index)?;
        let name = std::str::from_utf8(entry.name_raw())
            .context("ZIP filename is not UTF-8")?
            .to_owned();
        ensure!(
            entry.name() == name && FILES.contains(&name.as_str()),
            "unexpected ZIP entry {name:?}"
        );
        ensure!(
            entry.is_file() && !entry.is_symlink(),
            "{name}: expected regular file"
        );
        ensure!(
            entry.central_header_start() == central_offset,
            "noncontiguous ZIP directory"
        );
        let mut central = [0; 46];
        headers.seek(SeekFrom::Start(central_offset))?;
        headers.read_exact(&mut central)?;
        // ZIP central header: filename, extra field and comment lengths.
        central_offset += 46
            + [28, 30, 32]
                .into_iter()
                .map(|i| u64::from(u16::from_le_bytes([central[i], central[i + 1]])))
                .sum::<u64>();
        let mut local = [0; 30];
        headers.seek(SeekFrom::Start(entry.header_start()))?;
        headers.read_exact(&mut local)?;
        ensure!(
            usize::from(u16::from_le_bytes([local[26], local[27]])) == name.len(),
            "{name}: ZIP filename differs from local header"
        );
        let mut local_name = vec![0; name.len()];
        headers.read_exact(&mut local_name)?;
        ensure!(
            local_name == name.as_bytes(),
            "{name}: ZIP filename differs from local header"
        );
        let dest = destination.join(&name);
        let mut bytes = Vec::new();
        if name == SCRIPT {
            (&mut entry)
                .take(SCRIPT_LIMIT as u64)
                .read_to_end(&mut bytes)?;
        } else {
            entry.read_to_end(&mut bytes)?;
        }
        check_text(&name, &bytes)?;
        fs::create_dir_all(dest.parent().context("ZIP entry has no parent")?)?;
        fs::write(dest, bytes)?;
    }
    let mut signature = [0; 4];
    headers.seek(SeekFrom::Start(central_offset))?;
    headers.read_exact(&mut signature)?;
    ensure!(
        signature == *b"PK\x05\x06",
        "unexpected extra ZIP directory entries"
    );
    Ok(())
}
