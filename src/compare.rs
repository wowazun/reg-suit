use crate::{config::Core, pixels, report};
use anyhow::{Context, Result, ensure};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, fs, path::Path};
use walkdir::WalkDir;

#[derive(Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Comparison {
    pub failed_items: Vec<String>,
    pub new_items: Vec<String>,
    pub deleted_items: Vec<String>,
    pub passed_items: Vec<String>,
    pub expected_items: Vec<String>,
    pub actual_items: Vec<String>,
    pub diff_items: Vec<String>,
    pub actual_dir: String,
    pub expected_dir: String,
    pub diff_dir: String,
}

fn images(dir: &Path, exclude: Option<&Path>) -> Result<BTreeSet<String>> {
    let mut files = BTreeSet::new();
    for entry in WalkDir::new(dir)
        .follow_root_links(false)
        .into_iter()
        .filter_entry(|e| {
            e.depth() == 0
                || (Some(e.path()) != exclude && !e.file_name().to_string_lossy().starts_with('.'))
        })
    {
        let entry = entry?;
        if entry.file_type().is_file()
            && matches!(
                entry.path().extension().and_then(|s| s.to_str()),
                Some("png" | "jpg" | "jpeg" | "gif" | "bmp" | "tiff")
            )
        {
            let name = entry
                .path()
                .strip_prefix(dir)?
                .to_str()
                .context("Image path is not UTF-8")?;
            files.insert(name.replace(std::path::MAIN_SEPARATOR, "/"));
        }
    }
    Ok(files)
}

// Reserve every conventional output name before assigning fallbacks for
// collisions, including combinations such as x.jpg, x.png and x.jpg.png.
fn diff_paths<'a>(
    actual: &'a BTreeSet<String>,
    baseline: &BTreeSet<String>,
) -> Vec<(&'a String, Option<String>)> {
    let mut reserved = BTreeSet::new();
    let mut names: Vec<_> = actual
        .iter()
        .map(|name| {
            let path = baseline.contains(name).then(|| {
                let stem = name.rsplit_once('.').unwrap().0;
                let png = format!("{stem}.png");
                reserved.insert(png.clone());
                png
            });
            (name, path)
        })
        .collect();
    let mut used = BTreeSet::new();
    for (name, path) in &mut names {
        if let Some(png) = path
            && !used.insert(png.clone())
        {
            *png = format!("{name}.png");
            while !reserved.insert(png.clone()) {
                png.push_str(".png");
            }
        }
    }
    names
}

fn compare_one(core: &Core, actual: &Path, expected: &Path, diff: &Path) -> Result<bool> {
    let a = fs::read(actual)?;
    let b = fs::read(expected)?;
    if a == b {
        return Ok(true);
    }
    let actual = image::load_from_memory(&a)?.into_rgba8();
    let expected = image::load_from_memory(&b)?.into_rgba8();
    let (changed, output) = pixels::compare(
        &actual,
        &expected,
        core.matching_threshold,
        core.enable_antialias,
    )?;
    let passed = core.passes(
        changed,
        u64::from(output.width()) * u64::from(output.height()),
    );
    fs::create_dir_all(diff.parent().unwrap())?;
    output.save(diff)?;
    Ok(passed)
}

/// Compare a project against its local baseline. A dry run returns the
/// classification without replacing any files in the project.
pub fn run(root: &Path, core: &Core, dry_run: bool) -> Result<Comparison> {
    let root = root.canonicalize()?;
    let smart = core
        .ximgdiff
        .as_ref()
        .is_none_or(|x| x.invocation_type != "none");
    let source = root.join(&core.actual_dir);
    let source = source
        .canonicalize()
        .with_context(|| format!("Cannot open actualDir {}", source.display()))?;
    ensure!(source.is_dir(), "actualDir must be a directory");
    let base = root.join(&core.working_dir);
    if !dry_run {
        fs::create_dir_all(&base)?
    }
    let staging = if dry_run {
        tempfile::tempdir()?
    } else {
        tempfile::tempdir_in(&base)?
    };
    let stage = staging.path();
    let expected = base.join("expected");
    let real = if base.try_exists()? {
        let real = base.canonicalize()?;
        ensure!(
            real != source
                && !["actual", "diff", "expected"]
                    .iter()
                    .any(|d| source.starts_with(real.join(d))),
            "actualDir must be separate from the comparison directories"
        );
        Some(real)
    } else {
        None
    };
    ensure!(!expected.is_symlink(), "expected cannot be a symlink");
    let actual = images(&source, real.as_deref())?;
    let baseline = if expected.try_exists()? {
        ensure!(expected.is_dir(), "expected must be a directory");
        images(&expected, None)?
    } else {
        BTreeSet::new()
    };
    fs::create_dir(stage.join("actual"))?;
    fs::create_dir(stage.join("diff"))?;
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(core.concurrency.unwrap_or(4).min(actual.len().max(1)))
        .build()?;
    let names = diff_paths(&actual, &baseline);
    let results = pool.install(|| {
        names
            .par_iter()
            .map(|&(name, ref diff)| -> Result<_> {
                let copy = stage.join("actual").join(name);
                fs::create_dir_all(copy.parent().unwrap())?;
                fs::copy(source.join(name), &copy).with_context(|| format!("Copying {name}"))?;
                let Some(diff) = diff else {
                    return Ok(None);
                };
                let passed = compare_one(
                    core,
                    &copy,
                    &expected.join(name),
                    &stage.join("diff").join(diff),
                )
                .with_context(|| format!("Comparing {name}"))?;
                Ok(Some((name, passed, diff.clone())))
            })
            .collect::<Result<Vec<_>>>()
    })?;

    let mut failed_items = vec![];
    let mut passed_items = vec![];
    let mut diff_items = vec![];
    for (name, passed, diff) in results.into_iter().flatten() {
        if passed {
            passed_items.push(name.clone())
        } else {
            failed_items.push(name.clone());
            diff_items.push(diff)
        }
    }
    let result = Comparison {
        failed_items,
        passed_items,
        diff_items,
        new_items: actual.difference(&baseline).cloned().collect(),
        deleted_items: baseline.difference(&actual).cloned().collect(),
        expected_items: baseline.into_iter().collect(),
        actual_items: actual.into_iter().collect(),
        actual_dir: "actual".into(),
        expected_dir: "expected".into(),
        diff_dir: "diff".into(),
    };
    if !dry_run {
        report::write(&root, stage, &result, smart)?;
        fs::create_dir_all(expected)?;
        replace_outputs(&base, staging)?;
    }
    Ok(result)
}

// Only commit the staged snapshot once all comparisons and rendering succeed.
// If a rename fails (for example, an open file on Windows), put the old files back.
fn replace_outputs(base: &Path, stage: tempfile::TempDir) -> Result<()> {
    let mut moves = vec![];
    for name in [
        "actual",
        "diff",
        "index.html",
        "worker.js",
        "detector.wasm",
        "out.json",
    ] {
        let dest = base.join(name);
        let new = stage.path().join(name);
        if dest.is_symlink() || dest.try_exists()? {
            ensure!(
                dest.is_symlink() || dest.is_dir() == matches!(name, "actual" | "diff"),
                "Unexpected file type at {}",
                dest.display()
            );
            moves.push((dest.clone(), stage.path().join(format!("old-{name}"))));
        }
        if new.try_exists()? {
            moves.push((new, dest));
        }
    }
    for (i, (from, to)) in moves.iter().enumerate() {
        if let Err(err) = fs::rename(from, to) {
            for (old, new) in moves[..i].iter().rev() {
                if fs::rename(new, old).is_err() {
                    let backup = stage.keep();
                    return Err(err).with_context(|| {
                        format!("Could not restore snapshot. See {}", backup.display())
                    });
                }
            }
            return Err(err).with_context(|| format!("Could not replace {}", from.display()));
        }
    }
    Ok(())
}
