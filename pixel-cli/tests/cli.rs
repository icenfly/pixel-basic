use assert_cmd::Command;
use image::{Rgb, RgbImage};
use std::fs;
use tempfile::tempdir;

#[test]
fn init_exec_render_and_history_work() {
    let temp = tempdir().expect("temp dir");
    let project = temp.path().join("sample.pixel");
    let ops = temp.path().join("ops.json");
    let output = temp.path().join("out.png");

    Command::cargo_bin("pixel")
        .expect("binary")
        .args(["init", project.to_str().expect("utf8"), "--size", "4x4"])
        .assert()
        .success();

    fs::write(
        &ops,
        r#"{
  "ops": [
    {"op":"fill_rect","rect":{"x":0,"y":0,"width":4,"height":4},"color":{"r":255,"g":0,"b":0,"a":255}},
    {"op":"set_pixel","x":1,"y":1,"color":{"r":0,"g":0,"b":0,"a":255}}
  ]
}"#,
    )
    .expect("write ops");

    Command::cargo_bin("pixel")
        .expect("binary")
        .args([
            "exec",
            project.to_str().expect("utf8"),
            "--ops",
            ops.to_str().expect("utf8"),
        ])
        .assert()
        .success();

    Command::cargo_bin("pixel")
        .expect("binary")
        .args([
            "render",
            project.to_str().expect("utf8"),
            "--output",
            output.to_str().expect("utf8"),
            "--scale",
            "2",
        ])
        .assert()
        .success();

    assert!(output.exists(), "rendered image should exist");

    let history = Command::cargo_bin("pixel")
        .expect("binary")
        .args(["history", project.to_str().expect("utf8"), "--json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let history = String::from_utf8(history).expect("utf8");
    assert!(history.contains("\"current_revision\": 1"));
}

#[test]
fn dsl_exec_and_undo_redo_work() {
    let temp = tempdir().expect("temp dir");
    let project = temp.path().join("dsl.pixel");
    let program = temp.path().join("program.dsl");

    Command::cargo_bin("pixel")
        .expect("binary")
        .args(["init", project.to_str().expect("utf8"), "--size", "3x3"])
        .assert()
        .success();

    fs::write(
        &program,
        r#"
        add_layer hero
        select_layer hero
        fill_rect 0 0 3 3 #00FF00
        "#,
    )
    .expect("write dsl");

    Command::cargo_bin("pixel")
        .expect("binary")
        .args([
            "exec",
            project.to_str().expect("utf8"),
            "--dsl",
            program.to_str().expect("utf8"),
        ])
        .assert()
        .success();

    Command::cargo_bin("pixel")
        .expect("binary")
        .args(["undo", project.to_str().expect("utf8"), "--steps", "1"])
        .assert()
        .success();

    Command::cargo_bin("pixel")
        .expect("binary")
        .args(["redo", project.to_str().expect("utf8"), "--steps", "1"])
        .assert()
        .success();
}

#[test]
fn import_creates_project_from_jpeg() {
    let temp = tempdir().expect("temp dir");
    let source = temp.path().join("source.jpg");
    let project = temp.path().join("imported.pixel");
    let output = temp.path().join("rendered.png");

    let mut image = RgbImage::new(8, 6);
    for y in 0..6 {
        for x in 0..8 {
            let pixel = if x < 4 {
                Rgb([240, 32, 32])
            } else {
                Rgb([32, 144, 240])
            };
            image.put_pixel(x, y, pixel);
        }
    }
    image.save(&source).expect("save jpeg source");

    Command::cargo_bin("pixel")
        .expect("binary")
        .args([
            "import",
            source.to_str().expect("utf8"),
            "--project",
            project.to_str().expect("utf8"),
            "--size",
            "16x12",
            "--fit",
            "stretch",
            "--resample",
            "nearest",
        ])
        .assert()
        .success();

    let inspect = Command::cargo_bin("pixel")
        .expect("binary")
        .args(["inspect", project.to_str().expect("utf8"), "--json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let inspect = String::from_utf8(inspect).expect("utf8");
    assert!(inspect.contains("\"width\": 16"));
    assert!(inspect.contains("\"height\": 12"));

    Command::cargo_bin("pixel")
        .expect("binary")
        .args([
            "render",
            project.to_str().expect("utf8"),
            "--output",
            output.to_str().expect("utf8"),
            "--scale",
            "1",
        ])
        .assert()
        .success();

    assert!(output.exists(), "rendered imported image should exist");
}
