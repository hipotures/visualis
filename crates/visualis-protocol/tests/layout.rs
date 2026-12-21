use serde_json::Value;
use std::{fs, path::Path, process::Command};

#[test]
fn published_paths_must_match_document_identity() {
    let root = std::env::temp_dir().join(format!("visualis-layout-{}", std::process::id()));
    let definition: Value = serde_json::from_str(include_str!(
        "../../../protocol/examples/demo-tensor/definition.json"
    ))
    .unwrap();
    let measurement: Value = serde_json::from_str(include_str!(
        "../../../protocol/examples/demo-tensor/measurement.json"
    ))
    .unwrap();
    let experiment = root.join(definition["experiment_id"].as_str().unwrap());
    let definitions = experiment.join("definitions");
    let pending = experiment.join("pending");
    fs::create_dir_all(&definitions).unwrap();
    fs::create_dir_all(&pending).unwrap();
    let d = definitions.join("00000001.json");
    let m = pending.join(format!(
        "{}.json",
        measurement["measurement_id"].as_str().unwrap()
    ));
    fs::write(&d, definition.to_string()).unwrap();
    fs::write(&m, measurement.to_string()).unwrap();
    let run = |strict: bool, definition: &Path, measurement: &Path| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_visualis-protocol"));
        if strict {
            command.arg("--check-layout");
        }
        command.args([definition, measurement]).output().unwrap()
    };
    assert!(run(true, &d, &m).status.success());
    assert!(run(false, &d, &m).status.success());
    let status = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_visualis-protocol"))
            .arg("--spool-status")
            .arg(&root)
            .args(args)
            .output()
            .unwrap()
    };
    fs::write(pending.join("unpublished.tmp"), "not JSON").unwrap();
    let id = definition["experiment_id"].as_str().unwrap();
    fs::remove_file(&m).unwrap();
    let empty = status(&[]);
    assert!(empty.status.success());
    assert_eq!(
        empty.stdout,
        b"TOTAL pending=0 rejected=0 oldest=0s stale=0\n"
    );
    assert!(
        String::from_utf8_lossy(&status(&[id]).stdout).starts_with(&format!("{id}: pending=0"))
    );
    fs::write(&d, "invalid").unwrap();
    let invalid = status(&[]);
    assert!(!invalid.status.success());
    assert!(String::from_utf8_lossy(&invalid.stdout).contains(": pending=0 rejected=1"));
    fs::write(&d, definition.to_string()).unwrap();
    fs::write(&m, measurement.to_string()).unwrap();
    let healthy = status(&[]);
    assert!(healthy.status.success());
    assert!(String::from_utf8_lossy(&healthy.stdout).contains("TOTAL pending=1 rejected=0"));
    fs::File::open(&m)
        .unwrap()
        .set_times(fs::FileTimes::new().set_modified(std::time::UNIX_EPOCH))
        .unwrap();
    let stale = status(&["--max-age", "60"]);
    assert!(!stale.status.success());
    assert!(String::from_utf8_lossy(&stale.stdout).contains("stale=1"));
    for (wrong, content, is_definition, message) in [
        (
            definitions.join("00000002.json"),
            &definition,
            true,
            "filename mismatch",
        ),
        (
            pending.join("other-uuid.json"),
            &measurement,
            false,
            "filename mismatch",
        ),
        (
            root.join("other-experiment/pending")
                .join(m.file_name().unwrap()),
            &measurement,
            false,
            "experiment directory mismatch",
        ),
        (
            root.join("other-experiment/definitions/00000001.json"),
            &definition,
            true,
            "experiment directory mismatch",
        ),
    ] {
        fs::create_dir_all(wrong.parent().unwrap()).unwrap();
        fs::write(&wrong, content.to_string()).unwrap();
        for strict in [true, false] {
            let output = if is_definition {
                run(strict, &wrong, &m)
            } else {
                run(strict, &d, &wrong)
            };
            assert!(!output.status.success());
            assert!(String::from_utf8_lossy(&output.stderr).contains(message));
        }
    }
    let rejected = status(&[definition["experiment_id"].as_str().unwrap()]);
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stdout).contains("TOTAL pending=2 rejected=2"));
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("other-uuid.json"));
    let fixture = root.join("measurement.json");
    fs::copy(&m, &fixture).unwrap();
    assert!(run(false, &d, &fixture).status.success());
    assert!(!run(true, &d, &fixture).status.success());
    fs::remove_dir_all(root).unwrap();
}
