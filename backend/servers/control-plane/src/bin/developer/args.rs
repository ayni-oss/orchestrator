use super::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Args {
    pub cmd: String,
    pub pos: Vec<String>,
    opts: BTreeMap<String, Vec<String>>,
}

impl Args {
    pub fn parse(words: impl IntoIterator<Item = String>) -> Result<Self> {
        let mut args = Self::default();
        let mut words = words.into_iter().peekable();
        while let Some(word) = words.next() {
            if word == "--" {
                args.pos.extend(words);
                break;
            }
            if word == "-h" || word == "--help" {
                args.cmd = "help".into();
                if words.any(|w| w == "--json") {
                    args.opts
                        .entry("json".into())
                        .or_default()
                        .push(String::new());
                }
                return Ok(args);
            }
            if let Some(key) = word.strip_prefix("--") {
                args.option(key, &mut words)?;
            } else if word.starts_with('-') {
                return Err(Error::usage(format!(
                    "Unknown flag {word}. Use -- before literal text."
                )));
            } else {
                args.pos.push(word);
            }
        }
        let count = match args.pos.first().map(String::as_str) {
            Some("project" | "repo" | "plan" | "recovery") => 2,
            Some(_) => 1,
            None => return Err(Error::usage("Choose a command. See orchestrator --help.")),
        };
        if args.pos.len() < count {
            return Err(Error::usage("Missing subcommand. See orchestrator --help."));
        }
        args.cmd = args.pos.drain(..count).collect::<Vec<_>>().join(" ");
        args.check()?;
        Ok(args)
    }

    fn option(&mut self, key: &str, words: &mut impl Iterator<Item = String>) -> Result<()> {
        if self.opts.contains_key(key) && !matches!(key, "file" | "criterion") {
            return Err(Error::usage(format!("Duplicate --{key}")));
        }
        let value = match key {
            "json" | "build" | "publication" | "acknowledge-uncertainty" => String::new(),
            _ => words
                .next()
                .filter(|s| !s.starts_with("--") && !s.trim().is_empty())
                .ok_or_else(|| Error::usage(format!("Missing value for --{key}")))?,
        };
        self.opts.entry(key.to_string()).or_default().push(value);
        Ok(())
    }

    fn allowed_arguments(&self) -> Result<(&'static str, usize)> {
        Ok(match self.cmd.as_str() {
            "project list" | "plan review" | "recovery list" | "resume" | "pending" | "help" => {
                ("", 0)
            }
            "plan checks" => ("grant output", 0),
            "steps" => ("after limit", 0),
            "decide" => ("candidate criterion verdict reason approve", 0),
            "status" => ("page-token", 0),
            "project use" => ("", 1),
            "project create" => ("goal", 1),
            "project model" => (
                "connection input-tokens output-tokens total-tokens approve",
                1,
            ),
            "repo connect" => ("repo connection", 1),
            "repo status" => ("repo", 1),
            "repo allow" | "repo attach" => ("repo approve", 1),
            "repo inspect" => ("repo base", 1),
            "repo upgrade" | "repo review-builder" => ("repo base approve", 1),
            "repo prepare" => ("repo base seconds build registry signer approve", 1),
            "request" => (
                "repo base file criterion seconds tokens approve",
                usize::MAX,
            ),
            "continue" => ("file criterion seconds tokens approve", usize::MAX),
            "plan approve" | "run" | "publish" => ("approve", 0),
            "watch" => ("timeout", 0),
            "diff" | "quality" | "evidence" => ("output", 0),
            "cancel" => ("publication approve", 0),
            "recovery answer" => ("question answer", 0),
            "recovery propose" => ("feedback action reason seconds tokens", 0),
            "recovery confirm" => ("proposal acknowledge-uncertainty approve", 0),
            _ => {
                return Err(Error::usage(format!(
                    "Unknown command {}. See orchestrator --help.",
                    self.cmd
                )));
            }
        })
    }

    fn check(&self) -> Result<()> {
        let (keys, limit) = self.allowed_arguments()?;
        if self.cmd == "repo review-builder"
            && (self.get("base") != Some("main") || (self.pos.is_empty() && !self.flag("repo")))
        {
            return Err(Error::usage("Use repo review-builder ayni --base main."));
        }
        if self.cmd == "repo upgrade"
            && (!self.flag("base") || (self.pos.is_empty() && !self.flag("repo")))
        {
            return Err(Error::usage("Use repo upgrade REPO --base BRANCH."));
        }
        if self.cmd == "project model"
            && self.pos.is_empty()
            && ["input-tokens", "output-tokens", "total-tokens", "approve"]
                .iter()
                .any(|key| self.flag(key))
        {
            return Err(Error::usage(
                "Choose a model before setting limits or approving a change.",
            ));
        }
        if self.cmd == "decide" && self.all("criterion").len() != 1 {
            return Err(Error::usage(
                "Provide exactly one --criterion for this judgment.",
            ));
        }
        if self.pos.len() > limit
            || (self.cmd.starts_with("repo ") && self.flag("repo") && !self.pos.is_empty())
        {
            return Err(Error::usage(format!(
                "Unexpected extra argument to {}",
                self.cmd
            )));
        }
        for key in self.opts.keys() {
            if !matches!(
                key.as_str(),
                "json"
                    | "endpoint"
                    | "state"
                    | "workspace"
                    | "project"
                    | "conversation"
                    | "plan"
                    | "task"
                    | "attempt"
            ) && !keys.split_ascii_whitespace().any(|k| k == key)
            {
                return Err(Error::usage(format!("Unexpected --{key} for {}", self.cmd)));
            }
        }
        Ok(())
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.opts.get(key)?.first().map(String::as_str)
    }

    pub fn all(&self, key: &str) -> Vec<String> {
        self.opts.get(key).cloned().unwrap_or_default()
    }

    pub fn flag(&self, key: &str) -> bool {
        self.opts.contains_key(key)
    }

    pub fn number(&self, key: &str, default: u32) -> Result<u32> {
        self.get(key).map_or(Ok(default), |s| {
            s.parse()
                .map_err(|_| Error::usage(format!("Invalid --{key}, expected unsigned integer")))
        })
    }

    pub fn restore(&mut self, original: &Self) {
        let json = self.flag("json");
        self.clone_from(original);
        self.opts.remove("json");
        if json {
            self.opts.insert("json".into(), vec![String::new()]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn parse(input: &str) -> Result<Args> {
        Args::parse(input.split_whitespace().map(str::to_owned))
    }
    #[test]
    fn repeat_paths_and_preserve_objective() -> Result<()> {
        let a = parse("--json request --file a --file b -- --bare objective")?;
        assert_eq!(a.all("file"), ["a", "b"]);
        assert_eq!(a.pos, ["--bare", "objective"]);
        assert!(a.flag("json"));
        Ok(())
    }

    #[test]
    fn invalid_or_misplaced_options_are_never_ignored() {
        for input in [
            "run --approve",
            "run --build",
            "repo prepare a b",
            "repo upgrade --base main",
            "repo upgrade org/tool",
            "repo upgrade org/tool --base main --build",
            "repo upgrade org/tool --base main --repo other",
            "repo review-builder --base main",
            "repo review-builder ayni",
            "repo review-builder ayni --base alpha",
            "repo review-builder ayni --base main --file workflow.yml",
            "repo review-builder ayni --base main --dispatch",
            "publish --approve abc --approve xyz",
            "project",
            "status typo",
            "run --seconds 7",
            "repo status name --repo other",
        ] {
            assert!(parse(input).is_err(), "{input}");
        }
    }
}
