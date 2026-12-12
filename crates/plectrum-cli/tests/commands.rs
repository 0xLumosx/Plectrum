use std::{
    fs,
    process::{Command, Output},
};

fn run(args: &[&str], code: i32) -> Output {
    let o = Command::new(env!("CARGO_BIN_EXE_plectrum"))
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        o.status.code(),
        Some(code),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    o
}

#[test]
fn success_even_when_task_fails_and_deterministic_output() {
    let csv = "../plectrum-core/tests/data/trace.csv";
    let o = run(&["diagnose", csv], 0);
    assert_eq!(
        o.stdout,
        run(&["diagnose", csv, "--format", "json"], 0).stdout
    );
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["schema"], "plectrum.report.v1");
    assert_eq!(v["summary"]["fail"], 1);
    assert_eq!(
        v["input_sha256"]["trace"],
        plectrum_model::hash_reader(fs::File::open(csv).unwrap()).unwrap()
    );
    assert!(!String::from_utf8_lossy(&o.stdout).contains(env!("CARGO_MANIFEST_DIR")));
    let md = run(&["inspect", csv, "--format", "md"], 0);
    assert!(String::from_utf8_lossy(&md.stdout).contains("Coverage"));
    assert!(String::from_utf8_lossy(&run(&["demo"], 0).stdout).contains("unexpected_opening"));
}

#[test]
fn invalid_args_invalid_data_io_and_no_clobber() {
    run(&["diagnose"], 2);
    run(&["record", "--shm", "/plectrum_missing_out"], 2);
    run(&["demo", "--format", "bad"], 2);
    run(
        &[
            "diagnose",
            "../plectrum-core/tests/data/trace.csv",
            "--config",
            "Cargo.toml",
        ],
        2,
    );
    run(&["diagnose", "missing.csv"], 1);
    // Disposable test output stays in the remote Cargo target tree.
    let artifact = std::env::current_exe().unwrap().with_file_name(format!(
        "disposable-plectrum-test-{}.md",
        std::process::id()
    ));
    let path = artifact.to_str().unwrap();
    assert!(
        run(&["demo", "--format", "md", "--out", path], 0)
            .stdout
            .is_empty()
    );
    let previous = fs::read(path).unwrap();
    assert!(run(&["demo", "--out", path], 1).stdout.is_empty());
    assert_eq!(previous, fs::read(path).unwrap());
}
