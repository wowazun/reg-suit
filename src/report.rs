use crate::compare::Comparison;
use anyhow::{Result, ensure};
use std::{fmt::Write, fs, path::Path, process::Command};

fn filename(name: &str) -> String {
    name.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn url(name: &str) -> String {
    let mut path = String::new();
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
            path.push(byte as char)
        } else {
            write!(path, "%{byte:02X}").unwrap()
        }
    }
    path
}

fn figure(out: &mut String, label: &str, dir: &str, name: &str) {
    let path = url(name);
    write!(out,r#"<figure><figcaption>{label}</figcaption><a href="{dir}/{path}"><img alt="{label}" loading="lazy" src="{dir}/{path}"></a></figure>"#).unwrap();
}

fn html(result: &Comparison) -> String {
    let mut out = include_str!("report.html").to_owned();
    let groups = [
        ("Changed", &result.failed_items),
        ("New", &result.new_items),
        ("Deleted", &result.deleted_items),
        ("Passed", &result.passed_items),
    ];
    for (label, items) in groups {
        write!(
            out,
            "<a href=\"#{label}\">{label} <b>{}</b></a>",
            items.len()
        )
        .unwrap();
    }
    out.push_str("</nav></header><main>");
    for (label, items) in groups {
        write!(
            out,
            "<section id=\"{label}\"><h2>{label} <small>{}</small></h2>",
            items.len()
        )
        .unwrap();
        for (i, name) in items.iter().enumerate() {
            let open = if label == "Passed" { "" } else { " open" };
            write!(
                out,
                "<details{open}><summary>{}</summary><div>",
                filename(name)
            )
            .unwrap();
            if label != "New" {
                figure(&mut out, "Expected", "expected", name)
            }
            if label != "Deleted" {
                figure(&mut out, "Actual", "actual", name)
            }
            if label == "Changed" {
                figure(&mut out, "Difference", "diff", &result.diff_items[i])
            }
            out.push_str("</div></details>");
        }
        out.push_str("</section>");
    }
    out.push_str("</main></body></html>");
    out
}

pub fn write(root: &Path, stage: &Path, result: &Comparison, smart: bool) -> Result<()> {
    fs::write(stage.join("out.json"), serde_json::to_vec(result)?)?;
    // Reuse the optional browser UI and its WebAssembly worker, never the JS image comparator.
    // The interactive UI derives the PNG name from the source extension.
    // Use the standalone renderer when duplicate stems require custom paths.
    let conventional_names = result
        .failed_items
        .iter()
        .zip(&result.diff_items)
        .all(|(name, diff)| Path::new(name).with_extension("png") == Path::new(diff));
    if smart
        && conventional_names
        && root
            .ancestors()
            .any(|p| p.join("node_modules/reg-cli/dist/report.js").is_file())
    {
        let status = Command::new("node")
            .current_dir(root)
            .args([
                "-e",
                r#"
            const path = require('node:path');
            const base = process.argv[1];
            const report = require('reg-cli/dist/report').default;
            report({ ...require(path.join(base, 'out.json')), fromJSON: true, urlPrefix: '', json: path.join(base, 'out.json'),
                report: path.join(base, 'index.html'), enableClientAdditionalDetection: true });
        "#,
            ])
            .arg(stage)
            .status();
        match status {
            Ok(status) => {
                ensure!(status.success(), "reg-cli report rendering failed");
                return Ok(());
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    fs::write(stage.join("index.html"), html(result))?;
    Ok(())
}
