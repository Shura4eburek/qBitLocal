//! `qbl-publish` CLI contract (specs/002-update-channel/contracts/cli.md): key
//! generation, channel creation and publish version checks. Runs offline
//! (`--relay disabled`), each test with its own data directory.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_qbl-publish");

fn run(data_dir: &Path, args: &[&str]) -> Output {
    Command::new(BIN)
        .arg("--data-dir")
        .arg(data_dir)
        .arg("--relay")
        .arg("disabled")
        .args(args)
        .output()
        .expect("failed to run qbl-publish")
}

fn code(out: &Output) -> i32 {
    out.status.code().expect("qbl-publish terminated by signal")
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// A 64 KiB archive whose content (and so blake3) depends on `seed`.
fn archive(dir: &Path, name: &str, seed: u32) -> PathBuf {
    let path = dir.join(name);
    let bytes: Vec<u8> = (0..64 * 1024u32).map(|i| i.wrapping_mul(seed).wrapping_add(seed >> 3) as u8).collect();
    std::fs::write(&path, bytes).unwrap();
    path
}

#[test]
fn keygen_refuses_to_overwrite_without_force() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let key = dir.path().join("publisher.key");

    let first = run(&data, &["keygen", "--out", key.to_str().unwrap()]);
    assert_eq!(code(&first), 0, "stderr: {}", stderr(&first));
    let before = std::fs::read(&key).unwrap();

    let second = run(&data, &["keygen", "--out", key.to_str().unwrap()]);
    assert_eq!(code(&second), 1, "stderr: {}", stderr(&second));
    assert_eq!(std::fs::read(&key).unwrap(), before, "key file must not change");
}

#[test]
fn keygen_force_keeps_old_key_as_backup() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let key = dir.path().join("publisher.key");

    assert_eq!(code(&run(&data, &["keygen", "--out", key.to_str().unwrap()])), 0);
    let old = std::fs::read(&key).unwrap();

    let forced = run(&data, &["keygen", "--out", key.to_str().unwrap(), "--force"]);
    assert_eq!(code(&forced), 0, "stderr: {}", stderr(&forced));

    let new = std::fs::read(&key).unwrap();
    assert_ne!(new, old, "--force must write a new key");

    let backups: Vec<PathBuf> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("publisher.key.bak-"))
        })
        .collect();
    assert_eq!(backups.len(), 1, "expected one publisher.key.bak-* file, got {backups:?}");
    assert_eq!(std::fs::read(&backups[0]).unwrap(), old, "backup must hold the old key");
}

#[test]
fn publish_rejects_version_not_greater_or_conflicting() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let key = dir.path().join("publisher.key");
    let key_s = key.to_str().unwrap();

    assert_eq!(code(&run(&data, &["keygen", "--out", key_s])), 0);

    let created = run(&data, &["--json", "channel", "new", "--key", key_s]);
    assert_eq!(code(&created), 0, "stderr: {}", stderr(&created));
    let info: serde_json::Value = serde_json::from_slice(&created.stdout).expect("channel new --json output");
    let channel = info["channel"].as_str().expect("channel id in JSON").to_owned();

    let a = archive(dir.path(), "a.bin", 7);
    let b = archive(dir.path(), "b.bin", 13);
    let a_s = a.to_str().unwrap();
    let b_s = b.to_str().unwrap();

    // Nobody to replicate to: the version is written locally, then the wait times out (exit 2).
    let first = run(
        &data,
        &[
            "publish", a_s, "--channel", &channel, "--version", "1.1.0", "--key", key_s,
            "--wait-timeout", "1s",
        ],
    );
    assert_eq!(code(&first), 2, "stderr: {}", stderr(&first));

    // Older than the latest published version.
    let older = run(
        &data,
        &[
            "publish", b_s, "--channel", &channel, "--version", "1.0.0", "--key", key_s,
            "--wait-timeout", "1s",
        ],
    );
    assert_eq!(code(&older), 3, "stderr: {}", stderr(&older));

    // Same version, different content (VersionConflict).
    let conflict = run(
        &data,
        &[
            "publish", b_s, "--channel", &channel, "--version", "1.1.0", "--key", key_s,
            "--wait-timeout", "1s",
        ],
    );
    assert_eq!(code(&conflict), 3, "stderr: {}", stderr(&conflict));
}

#[test]
fn hash_and_doc_validation_and_seq_checks() {
    let dir = tempfile::tempdir().unwrap();
    let setup = dir.path().join("setup");
    let key = dir.path().join("publisher.key");
    let key_s = key.to_str().unwrap();
    assert_eq!(code(&run(&setup, &["keygen", "--out", key_s])), 0);
    let created = run(&setup, &["--json", "channel", "new", "--key", key_s]);
    assert_eq!(code(&created), 0, "stderr: {}", stderr(&created));
    let info: serde_json::Value = serde_json::from_slice(&created.stdout).unwrap();
    let channel = info["channel"].as_str().unwrap().to_owned();

    let doc_a = archive(dir.path(), "a.json", 3);
    let doc_b = archive(dir.path(), "b.json", 5);
    let expected_hash = blake3::hash(&std::fs::read(&doc_a).unwrap()).to_hex().to_string();
    let expected_size = std::fs::metadata(&doc_a).unwrap().len();
    let (a_s, b_s) = (doc_a.to_str().unwrap(), doc_b.to_str().unwrap());

    // `hash` text and JSON output.
    let h_txt = run(&setup, &["hash", a_s]);
    assert_eq!(code(&h_txt), 0, "stderr: {}", stderr(&h_txt));
    let stdout = String::from_utf8_lossy(&h_txt.stdout);
    assert!(stdout.contains(&expected_hash) && stdout.contains(&expected_size.to_string()), "{stdout}");
    let h_json = run(&setup, &["--json", "hash", a_s]);
    assert_eq!(code(&h_json), 0, "stderr: {}", stderr(&h_json));
    let hj: serde_json::Value = serde_json::from_slice(&h_json.stdout).unwrap();
    assert_eq!(hj["blake3"].as_str(), Some(expected_hash.as_str()));
    assert_eq!(hj["size"].as_u64(), Some(expected_size));

    // Invalid kind (exit 1) and oversized document (exit 3 + --blobs hint), both instant.
    let bad_kind = run(&setup, &["doc", "BadKind", a_s, "--channel", &channel, "--key", key_s]);
    assert_eq!(code(&bad_kind), 1, "stderr: {}", stderr(&bad_kind));
    let big = dir.path().join("big.bin");
    std::fs::write(&big, vec![0u8; 4 * 1024 * 1024 + 1]).unwrap();
    let too_big = run(&setup, &["doc", "catalog", big.to_str().unwrap(), "--channel", &channel, "--key", key_s]);
    assert_eq!(code(&too_big), 3, "stderr: {}", stderr(&too_big));
    assert!(stderr(&too_big).contains("--blobs"), "stderr: {}", stderr(&too_big));

    // Offline refresh calls run in parallel across two isolated data dirs.
    let data_no_seq = dir.path().join("no_seq");
    let data_seq = dir.path().join("seq");
    std::thread::scope(|s| {
        let ch = &channel;
        s.spawn(|| {
            let no_seq = run(&data_no_seq, &["doc", "catalog", a_s, "--channel", ch, "--key", key_s, "--wait-timeout", "1s"]);
            assert_eq!(code(&no_seq), 1, "stderr: {}", stderr(&no_seq));
            let st = run(&data_no_seq, &["doc-status", "--channel", ch, "--key", key_s]);
            assert_eq!(code(&st), 0, "stderr: {}", stderr(&st));
            let stdout = String::from_utf8_lossy(&st.stdout);
            assert!(stdout.contains("no documents"), "{stdout}");
        });
        s.spawn(|| {
            let first = run(&data_seq, &["doc", "catalog", a_s, "--channel", ch, "--key", key_s, "--seq", "2", "--wait-timeout", "1s"]);
            assert_eq!(code(&first), 2, "stderr: {}", stderr(&first));
            let lower = run(&data_seq, &["doc", "catalog", b_s, "--channel", ch, "--key", key_s, "--seq", "1", "--wait-timeout", "1s"]);
            assert_eq!(code(&lower), 3, "stderr: {}", stderr(&lower));
            let diff = run(&data_seq, &["doc", "catalog", b_s, "--channel", ch, "--key", key_s, "--seq", "2", "--wait-timeout", "1s"]);
            assert_eq!(code(&diff), 3, "stderr: {}", stderr(&diff));
            let same = run(&data_seq, &["doc", "catalog", a_s, "--channel", ch, "--key", key_s, "--seq", "2", "--wait-timeout", "1s"]);
            assert_eq!(code(&same), 2, "stderr: {}", stderr(&same));
        });
    });
}
