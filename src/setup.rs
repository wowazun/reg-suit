use crate::{
    Action, Cli, config,
    plugins::{Bridge, GIT, SIMPLE},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, IsTerminal, Write},
    path::Path,
    process::Command,
};

#[derive(clap::Args)]
pub struct Options {
    /// Plugin names, with or without reg- and -plugin.
    #[arg(short,long="plugin",num_args=1..,value_delimiter=',')]
    plugins: Vec<String>,
    #[arg(long)]
    use_yarn: bool,
    #[arg(long)]
    use_yarn_ws: bool,
}

fn ask(message: &str, default: &str) -> Result<String> {
    if !io::stdin().is_terminal() {
        return Ok(default.to_owned());
    }
    print!("{message} [{default}] ");
    io::stdout().flush()?;
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    Ok(if line.trim().is_empty() {
        default.into()
    } else {
        line.trim().to_owned()
    })
}
fn confirm(message: &str, default: bool) -> Result<bool> {
    let answer = ask(message, if default { "yes" } else { "no" })?;
    Ok(matches!(answer.to_lowercase().as_str(), "yes" | "y"))
}

fn normalize(name: &str) -> String {
    if name.starts_with("reg-") && name.ends_with("-plugin") {
        name.into()
    } else {
        format!("reg-{name}-plugin")
    }
}

fn installed(root: &Path) -> Result<Vec<String>> {
    let path = root.join("package.json");
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let manifest: Value = serde_json::from_slice(&fs::read(path)?)?;
    let mut names = vec![];
    for field in ["dependencies", "devDependencies"] {
        if let Some(map) = manifest[field].as_object() {
            for name in map.keys().filter(|n| normalize(n) == **n) {
                if !names.contains(name) {
                    names.push(name.clone())
                }
            }
        }
    }
    Ok(names)
}

fn install(root: &Path, args: &Options, names: &[String], cli: &Cli) -> Result<()> {
    let packages: Vec<_> = names
        .iter()
        .filter(|n| !matches!(n.as_str(), GIT | SIMPLE))
        .collect();
    if packages.is_empty() {
        return Ok(());
    }
    for name in &packages {
        ensure!(
            name.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)),
            "Invalid plugin name {name}"
        );
    }
    cli.info(format!("Installing {packages:?}"));
    if cli.test {
        return Ok(());
    }
    let mut cmd = if args.use_yarn || args.use_yarn_ws {
        let mut cmd = Command::new("yarn");
        cmd.args(["add", "-D"]);
        if args.use_yarn_ws {
            cmd.arg("-W");
        }
        cmd
    } else {
        let mut cmd = Command::new("npm");
        cmd.args(["install", "-D"]);
        cmd
    };
    ensure!(
        cmd.current_dir(root).args(packages).status()?.success(),
        "Plugin installation failed"
    );
    Ok(())
}

fn prepare(root: &Path, cli: &Cli, config: &mut Value, name: &str) -> Result<()> {
    let current = &config["plugins"][name];
    if !current.is_null() && !confirm(&format!("Override {name}?"), false)? {
        return Ok(());
    }
    let options = match name {
        GIT => json!({}),
        SIMPLE => {
            json!({"expectedKey":ask("Expected key","$EXPECTED_KEY")?,"actualKey":ask("Actual key","$ACTUAL_KEY")?})
        }
        _ => {
            let base = root.join(
                config["core"]["workingDir"]
                    .as_str()
                    .context("Invalid workingDir")?,
            );
            let plugins = json!({(name):{}});
            let (mut host, _) = Bridge::start(
                root,
                &base,
                cli,
                &config["core"],
                plugins.as_object().unwrap(),
            )?;
            let count = host
                .call(name, "", "questions", &Value::Null)?
                .as_u64()
                .context("Invalid question count")?;
            let mut answers = json!({});
            for index in 0..count {
                let q = host.call(
                    name,
                    "",
                    "question",
                    &json!({"index":index,"answers":answers}),
                )?;
                if q.is_null() {
                    continue;
                }
                let key = q["name"].as_str().context("Missing question name")?;
                let message = q["message"].as_str().unwrap_or(key);
                answers[key] = if q["type"] == "confirm" {
                    json!(confirm(message, false)?)
                } else {
                    json!(ask(message, q["default"].as_str().unwrap_or(""))?)
                };
            }
            host.call(name, "", "prepare", &answers)?
        }
    };
    let mut merged = current.as_object().cloned().unwrap_or_default();
    merged.extend(
        options
            .as_object()
            .context("Expected plugin options")?
            .clone(),
    );
    config["plugins"][name] = merged.into();
    Ok(())
}

pub fn run(root: &Path, path: &Path, cli: &Cli, args: &Options) -> Result<()> {
    let init = matches!(cli.command, Action::Init(_));
    let mut names: Vec<_> = args.plugins.iter().map(|n| normalize(n)).collect();
    if names.is_empty() && matches!(cli.command, Action::Prepare(_)) {
        names = installed(root)?;
    } else if names.is_empty() && io::stdin().is_terminal() {
        let choices: Vec<Value> = serde_json::from_str(include_str!(
            "../packages/reg-suit-cli/well-known-plugins.json"
        ))?;
        for choice in choices {
            cli.info(format!(
                "{} — {}",
                choice["name"].as_str().unwrap(),
                choice["description"].as_str().unwrap()
            ));
        }
        names = ask("Plugins (comma separated)", "")?
            .split(',')
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(normalize)
            .collect();
    }
    if !matches!(cli.command, Action::Prepare(_)) {
        install(root, args, &names, cli)?;
    }
    if matches!(cli.command, Action::Install(_)) {
        return Ok(());
    }
    let mut config = config::read(path, true)?;
    let core = &mut config["core"];
    if core.get("actualDir").is_none() {
        core["actualDir"] = json!("images")
    }
    if init {
        core["workingDir"] = json!(ask(
            "Working directory",
            core["workingDir"].as_str().context("Invalid workingDir")?
        )?);
        core["actualDir"] = json!(ask(
            "Actual images directory",
            core["actualDir"].as_str().context("Invalid actualDir")?
        )?);
        core["thresholdRate"] =
            json!(ask("Threshold rate", &core["thresholdRate"].to_string())?.parse::<f64>()?);
    }
    let settings = config::Core::parse(core)?;
    if cli.test {
        cli.info("Dry run: skipping configuration changes");
        return Ok(());
    }
    for name in names {
        prepare(root, cli, &mut config, &name)?;
    }
    if path.exists()
        && (!io::stdin().is_terminal() && init || !confirm("Update configuration?", true)?)
    {
        cli.info("Kept existing configuration");
        return Ok(());
    }
    fs::write(
        path,
        format!("{}\n", serde_json::to_string_pretty(&config)?),
    )?;
    cli.info(format!("Wrote {}", path.display()));
    if init {
        let dir = root.join(settings.actual_dir);
        fs::create_dir_all(&dir)?;
        let sample = dir.join("sample.png");
        if !sample.exists() && confirm("Create a sample image?", false)? {
            image::RgbaImage::from_pixel(160, 100, image::Rgba([32, 39, 59, 255])).save(sample)?;
        }
        let ignore = root.join(".gitignore");
        let working = settings.working_dir.to_string_lossy();
        if ignore.is_file()
            && !fs::read_to_string(&ignore)?
                .lines()
                .any(|line| line == working)
            && confirm("Append working directory to .gitignore?", false)?
        {
            writeln!(
                fs::OpenOptions::new().append(true).open(ignore)?,
                "\n{working}"
            )?;
        }
    }
    Ok(())
}
