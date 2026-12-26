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
