use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{
    env, fs,
    path::{Path, PathBuf},
};

pub fn project_root() -> Result<PathBuf> {
    let cwd = env::current_dir()?;
    Ok(cwd
        .ancestors()
        .take(10)
        .find(|p| p.join("package.json").is_file())
        .unwrap_or(&cwd)
        .to_owned())
}

pub fn read(path: &Path, create: bool) -> Result<Value> {
    let mut value: Value = match fs::read(path) {
        Ok(data) => serde_json::from_slice(&data)
            .with_context(|| format!("Invalid JSON in {}", path.display()))?,
        Err(err) if create && err.kind() == std::io::ErrorKind::NotFound => json!({}),
        Err(err) => {
            return Err(err).with_context(|| {
                format!("Cannot read {}. Run reg-suit init first", path.display())
            });
        }
    };
    let config = value
        .as_object_mut()
        .context("Expected a configuration object")?;
    let core = config
        .entry("core")
        .or_insert(json!({}))
        .as_object_mut()
        .context("core must be an object")?;
    core.entry("workingDir")
        .or_insert(json!(default_working_dir()));
    core.entry("thresholdRate").or_insert(json!(0));
    ensure!(
        config.entry("plugins").or_insert(json!({})).is_object(),
        "plugins must be an object"
    );
    Ok(value)
}

pub fn expand(value: &mut Value) -> Result<()> {
    match value {
        Value::Object(map) => {
            for item in map.values_mut() {
                expand(item)?
            }
        }
        Value::Array(array) => {
            for item in array {
                expand(item)?
            }
        }
        Value::String(s) => *s = substitute(s, |name| env::var(name).ok())?,
        _ => (),
    }
    Ok(())
}

// Expand once so literal dollars and values containing dollars stay literal.
fn substitute(mut s: &str, lookup: impl Fn(&str) -> Option<String>) -> Result<String> {
    let mut result = String::new();
    while let Some((prefix, rest)) = s.split_once('$') {
        result.push_str(prefix);
        if let Some(tail) = rest.strip_prefix('$') {
            result.push('$');
            s = tail;
            continue;
        }
        let (name, tail) = if let Some(braced) = rest.strip_prefix('{') {
            braced
                .split_once('}')
                .context("Unclosed environment placeholder")?
        } else {
            rest.split_at(
                rest.bytes()
                    .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
                    .count(),
            )
        };
        if name.is_empty() {
            result.push('$')
        } else {
            result.push_str(
                &lookup(name).with_context(|| format!("Missing environment variable {name}"))?,
            );
        }
        s = tail;
    }
    result.push_str(s);
    Ok(result)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Core {
    pub actual_dir: PathBuf,
    #[serde(default = "default_working_dir")]
    pub working_dir: PathBuf,
    pub ximgdiff: Option<Ximgdiff>,
    #[serde(default)]
    pub threshold_rate: f64,
    pub threshold: Option<f64>,
    pub threshold_pixel: Option<u64>,
    #[serde(default)]
    pub matching_threshold: f64,
    #[serde(default)]
    pub enable_antialias: bool,
    pub concurrency: Option<usize>,
}

fn default_working_dir() -> PathBuf {
    ".reg".into()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ximgdiff {
    pub invocation_type: String,
}

impl Core {
    pub fn parse(value: &Value) -> Result<Self> {
        let core: Self =
            serde_json::from_value(value.clone()).context("Invalid core configuration")?;
        ensure!(
            !core.actual_dir.as_os_str().is_empty() && !core.working_dir.as_os_str().is_empty(),
            "actualDir and workingDir must be nonempty"
        );
        for (field, rate) in [
            ("threshold", core.threshold.unwrap_or_default()),
            ("thresholdRate", core.threshold_rate),
            ("matchingThreshold", core.matching_threshold),
        ] {
            ensure!(
                (0.0..=1.0).contains(&rate),
                "{field} must be between 0 and 1"
            )
        }
        ensure!(core.concurrency != Some(0), "concurrency must be positive");
        Ok(core)
    }

    pub fn passes(&self, count: u64, total: u64) -> bool {
        if let Some(tolerance) = self.threshold_pixel {
            return count <= tolerance;
        }
        let rate = if self.threshold_rate == 0.0 {
            self.threshold.unwrap_or_default()
        } else {
            self.threshold_rate
        };
        count as f64 / total as f64 <= rate
    }
}

pub fn enabled_plugins(value: &Map<String, Value>) -> Map<String, Value> {
    value
        .iter()
        .filter(|(_, v)| !matches!(v, Value::Null | Value::Bool(false)) && v["disabled"] != true)
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn placeholders() {
        let result = substitute("$$KEY/${KEY}/$KEY.png", |k| {
            (k == "KEY").then(|| "$VALUE".into())
        })
        .unwrap();
        assert_eq!(result, "$KEY/$VALUE/$VALUE.png");
        assert!(substitute("$UNSET", |_| None).is_err());
    }
}
