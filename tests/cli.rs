use image::{Rgb, RgbImage};
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
use tempfile::tempdir;

fn cli(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_reg-suit"))
        .current_dir(dir)
        .args(args)
        .env("REG_TEST_VALUE", "fixture")
        .output()
        .unwrap()
}
fn success(dir: &Path, args: &[&str]) -> String {
    let out = cli(dir, args);
    assert!(
        out.status.success(),
        "{:?}: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}
fn read(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}
fn write(path: &Path, config: Value) {
    fs::write(path, config.to_string()).unwrap()
}
fn picture(path: &Path, changed: bool) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut img = RgbImage::new(2, 2);
    if changed {
        img.put_pixel(1, 0, Rgb([255; 3]))
    }
    img.save(path).unwrap()
}

#[test]
fn compare_from_subdirectory_and_refresh_report() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    write(&root.join("package.json"), json!({}));
    write(
        &root.join("custom.json"),
        json!({"core":{"actualDir":"$REG_TEST_VALUE","workingDir":"results","concurrency":2}}),
    );
    let images = root.join("fixture");
    let base = root.join("results");
    picture(&images.join("same.png"), false);
    picture(&images.join("added.png"), false);
    let name = "sub/n #&.bmp";
    picture(&images.join(name), true);
    fs::write(images.join("ignore.txt"), "ignored").unwrap();
    picture(&base.join("expected/same.png"), false);
    picture(&base.join("expected/gone.png"), false);
    picture(&base.join("expected").join(name), false);
    success(&images, &["-c", "custom.json", "compare", "-v"]);
    let json = read(&base.join("out.json"));
    assert_eq!(
        json,
        json!({
            "failedItems":[name],"newItems":["added.png"],"passedItems":["same.png"],"deletedItems":["gone.png"],
            "expectedItems":["gone.png","same.png",name],"actualItems":["added.png","same.png",name],
            "diffItems":["sub/n #&.png"],"actualDir":"actual","diffDir":"diff","expectedDir":"expected"
        })
    );
    assert!(!base.join("actual/ignore.txt").exists());
    let html = fs::read_to_string(base.join("index.html")).unwrap();
    assert!(html.contains("diff/sub/n%20%23%26.png"));
    assert!(html.contains("n #&amp;.bmp"));
    let diff = base.join("diff/sub/n #&.png");
    assert_eq!(
        image::open(&diff).unwrap().to_rgb8().get_pixel(1, 0).0,
        [255, 0, 0]
    );
    picture(&images.join(name), false);
    fs::remove_file(images.join("added.png")).unwrap();
    assert!(success(root, &["compare", "-q", "-c", "custom.json"]).is_empty());
    assert!(!diff.exists());
    assert!(!base.join("actual/added.png").exists());
    assert_eq!(
        read(&base.join("out.json"))["passedItems"],
        json!(["same.png", name])
    );
}

#[test]
fn thresholds_and_formats() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    for ext in ["jpg", "jpeg", "tiff", "gif", "bmp", "png"] {
        picture(&root.join(format!("images/test.{ext}")), true);
        picture(&root.join(format!(".reg/expected/test.{ext}")), false);
    }
    let config = root.join("regconfig.json");
    write(
        &config,
        json!({"core":{"actualDir":"images","thresholdRate":1,"thresholdPixel":0}}),
    );
    success(root, &["compare"]);
    let report = read(&root.join(".reg/out.json"));
    assert_eq!(report["failedItems"].as_array().unwrap().len(), 6);
    for file in report["diffItems"].as_array().unwrap() {
        assert!(
            root.join(".reg/diff")
                .join(file.as_str().unwrap())
                .is_file()
        )
    }
    for (field, value, passed) in [
        ("thresholdRate", 0.25, true),
        ("threshold", 0.24, false),
        ("matchingThreshold", 1.0, true),
    ] {
        write(
            &config,
            json!({"core":{"actualDir":"images",(field):value}}),
        );
        success(root, &["compare"]);
        let result = read(&root.join(".reg/out.json"));
        assert_eq!(
            result["passedItems"]
                .as_array()
                .unwrap()
                .contains(&json!("test.png")),
            passed
        );
    }
}

#[test]
fn init_and_dry_run() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    success(root, &["init", "--test"]);
    assert_eq!(root.read_dir().unwrap().count(), 0);
    success(root, &["init", "-p", "keygen-git-hash"]);
    assert_eq!(
        read(&root.join("regconfig.json"))["plugins"]["reg-keygen-git-hash-plugin"],
        json!({})
    );
    picture(&root.join("images/screen.png"), false);
    let log = success(root, &["--test", "run"]);
    assert!(log.contains("New items: 1"));
    assert!(!root.join(".reg").exists());
    success(root, &["prepare", "-p", "simple-keygen"]);
    assert_eq!(
        read(&root.join("regconfig.json"))["plugins"]["reg-simple-keygen-plugin"]["actualKey"],
        "$ACTUAL_KEY"
    );
}

#[test]
fn bad_input_preserves_existing_report_and_original_files() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let path = root.join("regconfig.json");
    write(&path, json!({"core":{"actualDir":"images"}}));
    assert!(!cli(root, &["publish"]).status.success());
    picture(&root.join("images/x.png"), false);
    picture(&root.join(".reg/expected/x.png"), false);
    success(root, &["run"]);
    let report = read(&root.join(".reg/out.json"));
    fs::write(root.join("images/x.png"), "invalid").unwrap();
    assert!(!cli(root, &["compare"]).status.success());
    assert_eq!(read(&root.join(".reg/out.json")), report);
    for settings in [
        json!({"actualDir":".reg/actual"}),
        json!({"actualDir":"images","thresholdRate":-0.1}),
        json!({"actualDir":"missing"}),
        json!({"actualDir":"images","concurrency":0}),
    ] {
        write(&path, json!({"core":settings}));
        assert!(!cli(root, &["compare"]).status.success());
        assert!(image::open(root.join(".reg/actual/x.png")).is_ok());
    }
}

#[test]
fn plugin_lifecycle() {
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("Skipping npm plugin test, Node.js unavailable");
        return;
    }
    let temp = tempdir().unwrap();
    let root = temp.path();
    let path = root.join("regconfig.json");
    write(
        &path,
        json!({"core":{"actualDir":"images"},"plugins":{
            "reg-simple-keygen-plugin":{"expectedKey":"prev-${REG_TEST_VALUE}","actualKey":"$$current"},
            "./publisher.cjs":{"nested":["$REG_TEST_VALUE"]},"./broken.cjs":{},"./notify.cjs":{},
            "./disabled.cjs":{"disabled":true,"secret":"$MISSING_REG_SECRET"}
        }}),
    );
    fs::write(root.join("publisher.cjs"),r#"
        const fs=require("fs");
        module.exports=()=>({publisher:{
            init({workingDirs,options}){this.dirs=workingDirs;this.opt=options},
            async fetch(key){
                if(key!=="prev-fixture" || this.opt.nested[0]!=="fixture")throw Error("Bad config");
                fs.mkdirSync(this.dirs.expectedDir,{recursive:true});
                fs.copyFileSync("images/x.png",this.dirs.expectedDir+"/x.png");
            },
            async publish(key){
                if(key!=="$current" || !fs.existsSync(this.dirs.base+"/index.html"))throw Error("Bad publish");
                return { reportUrl:"https://example.invalid/report" }
            }
        }})"#).unwrap();
    fs::write(
        root.join("broken.cjs"),
        r#"module.exports=()=>({notifier:{init(){},notify(){throw Error('failed notifier')}}})"#,
    )
    .unwrap();
    fs::write(root.join("notify.cjs"),r#"exports.default=()=>({notifier:{init(){},notify(p){require("fs").writeFileSync("sent.json",JSON.stringify(p))}}})"#).unwrap();
    picture(&root.join("images/x.png"), false);
    success(root, &["run", "-t"]);
    assert!(!root.join(".reg").exists());
    assert!(!root.join("sent.json").exists());
    success(root, &["sync-expected"]);
    assert!(root.join(".reg/expected/x.png").is_file());
    assert!(!root.join(".reg/out.json").exists());
    success(root, &["run"]);
    let sent = root.join("sent.json");
    let result = read(&sent);
    assert_eq!(result["expectedKey"], "prev-fixture");
    assert_eq!(result["actualKey"], "$current");
    assert_eq!(result["reportUrl"], "https://example.invalid/report");
    assert_eq!(result["comparisonResult"]["passedItems"], json!(["x.png"]));
    fs::remove_file(&sent).unwrap();
    success(root, &["publish"]);
    assert!(!sent.exists());
    success(root, &["publish", "-n"]);
    assert_eq!(read(&sent), result);
}

#[test]
fn working_directory_below_image_root_is_excluded() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    write(
        &root.join("regconfig.json"),
        json!({"core":{"actualDir":".","workingDir":"reports"}}),
    );
    picture(&root.join("images/view.png"), true);
    for _ in 0..2 {
        success(root, &["compare"]);
        assert_eq!(
            read(&root.join("reports/out.json"))["actualItems"],
            json!(["images/view.png"])
        );
    }
}

#[test]
fn external_generator_and_publisher_errors() {
    if Command::new("node").arg("--version").output().is_err() {
        return;
    }
    let temp = tempdir().unwrap();
    let root = temp.path();
    let config = root.join("regconfig.json");
    write(
        &config,
        json!({"core":{"actualDir":"images"},"plugins":{"./plugin.cjs":{}}}),
    );
    picture(&root.join("images/x.png"), true);
    fs::write(
        root.join("plugin.cjs"),
        r#"
        module.exports=()=>({
            keyGenerator:{
                init(){},
                getExpectedKey(){throw Error("no baseline")},
                getActualKey(){return "custom"}
            },
            publisher:{
                init(){},
                fetch(){throw Error("unexpected fetch")},
                publish(key){throw Error("failed to publish "+key)}
            }
        })
    "#,
    )
    .unwrap();
    let out = cli(root, &["run"]);
    assert!(!out.status.success());
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(
        err.contains("no baseline") && err.contains("failed to publish custom"),
        "{err}"
    );
    assert!(root.join(".reg/out.json").exists());
}
