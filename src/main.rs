mod plugins;
mod setup;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use reg_suit::{Comparison, compare, config};
use serde_json::json;
use std::{
    fs,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Parser)]
#[command(version, about, arg_required_else_help = true)]
struct Cli {
    #[arg(short, long, global = true, default_value = "regconfig.json")]
    config: PathBuf,
    /// Run without changing project files, fetching, publishing or notifying.
    #[arg(short, long, global = true)]
    test: bool,
    #[arg(short, long, global = true)]
    quiet: bool,
    #[arg(short, long, global = true)]
    verbose: bool,
    #[arg(long, global = true, hide = true)]
    use_dev_core: bool,
    #[command(subcommand)]
    command: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Configure a project and optionally install plugins.
    Init(setup::Options),
    /// Install selected plugins.
    Install(setup::Options),
    /// Configure installed plugins.
    Prepare(setup::Options),
    /// Fetch, compare, publish and notify.
    #[command(alias = "run-all")]
    Run,
    /// Download the expected snapshot.
    SyncExpected,
    /// Compare current images to the expected snapshot and write a report.
    Compare,
    /// Publish a previous comparison.
    Publish {
        /// Send notifications after publishing.
        #[arg(short, long)]
        notification: bool,
    },
}
impl Cli {
    fn info(&self, message: impl std::fmt::Display) {
        if !self.quiet {
            println!("{message}")
        }
    }
    fn warn(&self, message: impl std::fmt::Display) {
        if !self.quiet {
            eprintln!("Warning: {message}")
        }
    }
    fn summary(&self, result: &Comparison) {
        self.info("Comparison Complete");
        for (kind, items) in [
            ("Changed", &result.failed_items),
            ("New", &result.new_items),
            ("Deleted", &result.deleted_items),
            ("Passed", &result.passed_items),
        ] {
            self.info(format!("   {kind} items: {}", items.len()));
            if self.verbose {
                for item in items {
                    self.info(format!("     {item}"))
                }
            }
        }
    }

    fn execute(&self) -> Result<()> {
        let root = config::project_root()?;
        let path = root.join(&self.config);
        match &self.command {
            Action::Init(args) | Action::Install(args) | Action::Prepare(args) => {
                return setup::run(&root, &path, self, args);
            }
            _ => (),
        }
        let mut config = config::read(&path, false)?;
        config["plugins"] = config::enabled_plugins(config["plugins"].as_object().unwrap()).into();
        config::expand(&mut config)?;
        let core = config::Core::parse(&config["core"])?;
        let base = root.join(&core.working_dir);
        if self.verbose {
            self.info(format!("Working directory: {}", base.display()))
        }
        let mut plugins = plugins::Plugins::load(&root, &base, self, &config)?;
        let expected = plugins.snapshot_key(true);
        if let Some(key) = &expected {
            self.info(format!("Detected the previous snapshot key: '{key}'"))
        }
        if self.test {
            self.info("Dry run: no changes will be saved.")
        }
        if matches!(self.command, Action::Run | Action::SyncExpected) && !self.test {
            plugins.fetch(expected.as_deref())?;
        }
        let result = match self.command {
            Action::SyncExpected => return Ok(()),
            Action::Publish { .. } => {
                let data = fs::read(base.join("out.json"))
                    .context("Missing out.json. Run reg-suit compare first")?;
                serde_json::from_slice::<Comparison>(&data)
                    .context("Invalid out.json. Run reg-suit compare first")?
            }
            _ => {
                let result = compare(&root, &core, self.test)?;
                self.summary(&result);
                result
            }
        };
        if matches!(self.command, Action::Compare) {
            return Ok(());
        }
        let actual = plugins.snapshot_key(false).unwrap_or_else(|| {
            format!(
                "snapshot_{}",
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs()
            )
        });
        self.info(format!("The current snapshot key: '{actual}'"));
        if self.test {
            return Ok(());
        }
        let url = plugins.publish(&actual)?;
        if let Some(url) = &url {
            self.info(format!("Report URL: {url}"))
        }
        if matches!(
            self.command,
            Action::Run | Action::Publish { notification: true }
        ) {
            let mut params =
                json!({"expectedKey":expected,"actualKey":actual,"comparisonResult":result});
            if let Some(url) = url {
                params["reportUrl"] = json!(url)
            }
            plugins.notify(&params);
        }
        Ok(())
    }
}

fn main() -> Result<()> {
    Cli::parse().execute()
}
