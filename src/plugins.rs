use crate::Cli;
use anyhow::{Context, Result, bail, ensure};
use reg_suit::git::Git;
use serde_json::{Map, Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, ChildStdout, Command, Stdio},
};

pub const GIT: &str = "reg-keygen-git-hash-plugin";
pub const SIMPLE: &str = "reg-simple-keygen-plugin";

pub struct Bridge {
    child: Child,
    output: BufReader<ChildStdout>,
}
impl Bridge {
    pub fn start(
        root: &Path,
        base: &Path,
        cli: &Cli,
        core: &Value,
        plugins: &Map<String, Value>,
    ) -> Result<(Self, Value)> {
        let mut child = Command::new("node")
            .arg("-e")
            .arg(include_str!("bridge.cjs"))
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .context("Node.js is required for npm plugins")?;
        let output = BufReader::new(child.stdout.take().unwrap());
        let mut bridge = Self { child, output };
        let context = json!({
            "coreConfig": core,
            "workingDirs": {
                "base": base,
                "actualDir": base.join("actual"),
                "expectedDir": base.join("expected"),
                "diffDir": base.join("diff")
            },
            "noEmit": cli.test,
            "quiet": cli.quiet,
            "verbose": cli.verbose,
            "plugins": plugins
        });
        let roles = bridge.call("", "", "load", &context)?;
        Ok((bridge, roles))
    }
    pub fn call(&mut self, name: &str, role: &str, method: &str, value: &Value) -> Result<Value> {
        let input = self.child.stdin.as_mut().unwrap();
        serde_json::to_writer(
            &mut *input,
            &json!({"name":name,"role":role,"method":method,"value":value}),
        )?;
        input.write_all(b"\n")?;
        input.flush()?;
        let mut line = String::new();
        ensure!(
            self.output.read_line(&mut line)? > 0,
            "Plugin host exited during {method}"
        );
        let mut response: Value = serde_json::from_str(&line).context("Invalid plugin response")?;
        if let Some(error) = response["error"].as_str() {
            bail!("{name} {method}: {error}")
        }
        Ok(response["result"].take())
    }
}
impl Drop for Bridge {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let _ = self.child.wait();
    }
}

pub struct Plugins<'a> {
    root: &'a Path,
    cli: &'a Cli,
    bridge: Option<Bridge>,
    generator: Option<String>,
    simple: Value,
    publisher: Option<String>,
    notifiers: Vec<String>,
}

impl<'a> Plugins<'a> {
    pub fn load(root: &'a Path, base: &Path, cli: &'a Cli, config: &Value) -> Result<Self> {
        let mut external = config["plugins"].as_object().unwrap().clone();
        let mut generators = vec![];
        let mut publishers = vec![];
        let mut notifiers = vec![];
        for name in [GIT, SIMPLE] {
            if external.shift_remove(name).is_some() {
                generators.push(name.to_owned())
            }
        }
        let mut bridge = None;
        if !external.is_empty() {
            let (host, roles) = Bridge::start(root, base, cli, &config["core"], &external)?;
            for (name, list) in roles.as_object().context("Invalid plugin list")? {
                for role in list.as_array().context("Invalid plugin roles")? {
                    match role.as_str() {
                        Some("keyGenerator") => generators.push(name.clone()),
                        Some("publisher") => publishers.push(name.clone()),
                        Some("notifier") => notifiers.push(name.clone()),
                        _ => bail!("Unknown role for {name}"),
                    }
                }
            }
            bridge = Some(host);
        }
        let choose = |mut names: Vec<String>, role: &str| {
            if names.len() > 1 {
                cli.warn(format!(
                    "Multiple {role} plugins, skipping: {}",
                    names.join(", ")
                ));
                None
            } else {
                names.pop()
            }
        };
        let generator = choose(generators, "key generator");
        let publisher = choose(publishers, "publisher");
        if let Some(host) = bridge.as_mut() {
            for (name, role) in generator
                .iter()
                .map(|n| (n, "keyGenerator"))
                .chain(publisher.iter().map(|n| (n, "publisher")))
                .chain(notifiers.iter().map(|n| (n, "notifier")))
            {
                if external.contains_key(name) {
                    host.call(name, role, "init", &Value::Null)?;
                }
            }
        }
        Ok(Self {
            root,
            cli,
            bridge,
            generator,
            simple: config["plugins"][SIMPLE].clone(),
            publisher,
            notifiers,
        })
    }

    fn key(&mut self, expected: bool) -> Result<Option<String>> {
        let key = match self.generator.as_deref() {
            None => return Ok(None),
            Some(GIT) => {
                return if expected {
                    Git(self.root).expected()
                } else {
                    Git(self.root).actual().map(Some)
                };
            }
            Some(SIMPLE) => self.simple[if expected { "expectedKey" } else { "actualKey" }].clone(),
            Some(name) => self.bridge.as_mut().unwrap().call(
                name,
                "keyGenerator",
                if expected {
                    "getExpectedKey"
                } else {
                    "getActualKey"
                },
                &Value::Null,
            )?,
        };
        Ok(key.as_str().filter(|s| !s.is_empty()).map(String::from))
    }
    pub fn snapshot_key(&mut self, expected: bool) -> Option<String> {
        self.key(expected).unwrap_or_else(|e| {
            self.cli
                .warn(format!("Could not determine snapshot key: {e:#}"));
            None
        })
    }
    pub fn fetch(&mut self, key: Option<&str>) -> Result<()> {
        if let (Some(name), Some(key)) = (&self.publisher, key) {
            self.bridge
                .as_mut()
                .unwrap()
                .call(name, "publisher", "fetch", &json!(key))?;
        } else {
            self.cli
                .info("Skipping fetch (no publisher or expected key)")
        }
        Ok(())
    }
    pub fn publish(&mut self, key: &str) -> Result<Option<String>> {
        if let Some(name) = &self.publisher {
            let response =
                self.bridge
                    .as_mut()
                    .unwrap()
                    .call(name, "publisher", "publish", &json!(key))?;
            return Ok(response.as_str().map(String::from));
        }
        self.cli.info("Skipping publish (no publisher)");
        Ok(None)
    }
    pub fn notify(&mut self, params: &Value) {
        for name in &self.notifiers {
            if let Err(e) = self
                .bridge
                .as_mut()
                .unwrap()
                .call(name, "notifier", "notify", params)
            {
                self.cli.warn(format!("Notification failed: {e:#}"));
            }
        }
    }
}
