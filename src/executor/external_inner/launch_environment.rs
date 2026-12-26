use super::*;
use std::collections::HashMap;
use std::sync::OnceLock;

static TRUSTED_ENVIRONMENT: OnceLock<HashMap<String, String>> = OnceLock::new();

pub(crate) fn export_managed_launch_environment() -> Result<Vec<(String, String)>, String> {
    TRUSTED_ENVIRONMENT.get()
        .map(|env| env.iter().map(|(key, value)| (key.clone(), value.clone())).collect())
        .ok_or_else(|| "managed launch environment is not captured".to_string())
}

pub(crate) fn import_managed_launch_environment(entries: Vec<(String, String)>) -> Result<(), String> {
    TRUSTED_ENVIRONMENT.set(entries.into_iter().collect())
        .map_err(|_| "managed launch environment is already captured".to_string())
}

fn tracked(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    name.starts_with("LD_")
        || name.starts_with("DYLD_")
        || name.starts_with("PYTHON")
        || name.starts_with("PERL")
        || name.starts_with("RUBY")
        || name.starts_with("NODE_")
        || name.starts_with("DOTNET_")
        || name.starts_with("COMPLUS_")
        || name.starts_with("MALLOC_")
        || name.starts_with("BASH_FUNC_")
        || matches!(
            name.as_str(),
            "BASH_ENV" | "ENV" | "PATH" | "IFS" | "CDPATH" | "GLOBIGNORE"
                | "SHELLOPTS" | "BASHOPTS" | "BASH_LOADABLES_PATH" | "PROMPT_COMMAND"
                | "PS4" | "JAVA_TOOL_OPTIONS" | "_JAVA_OPTIONS" | "JDK_JAVA_OPTIONS"
                | "CLASSPATH" | "GCONV_PATH" | "LOCPATH" | "NLSPATH" | "GLIBC_TUNABLES"
        )
}

fn matches_trusted(trusted: &HashMap<String, String>, pairs: &[(String, String)]) -> bool {
    let current: HashMap<&str, &str> = pairs.iter()
        .filter(|(name, _)| tracked(name))
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    trusted.len() == current.len()
        && trusted.iter().all(|(name, value)| current.get(name.as_str()) == Some(&value.as_str()))
}

impl Executor {
    /// Capture the child environment after trusted startup and before managed input.
    pub fn managed_capture_launch_environment(&self) -> Result<(), String> {
        let trusted = self.compose_child_environment().into_iter()
            .filter(|(name, _)| tracked(name))
            .collect();
        TRUSTED_ENVIRONMENT.set(trusted)
            .map_err(|_| "managed launch environment is already captured".to_string())
    }

    pub(in crate::executor) fn managed_guard_launch_environment(
        &self,
        pairs: &[(String, String)],
    ) -> Result<(), ExecuteError> {
        if !crate::managed::active() || !crate::managed::callback_installed() {
            return Ok(());
        }
        if TRUSTED_ENVIRONMENT.get().is_some_and(|trusted| matches_trusted(trusted, pairs)) {
            return Ok(());
        }
        crate::managed::deny();
        Err(ExecuteError::HostCancelled)
    }

    pub(in crate::executor) fn managed_guard_cleared_command_environment(
        &self,
        command: &std::process::Command,
    ) -> Result<(), ExecuteError> {
        if !crate::managed::active() || !crate::managed::callback_installed() {
            return Ok(());
        }
        let mut current: HashMap<String, Option<&std::ffi::OsStr>> = HashMap::new();
        for (name, value) in command.get_envs() {
            let Some(name) = name.to_str() else {
                crate::managed::deny();
                return Err(ExecuteError::HostCancelled);
            };
            if tracked(name) {
                if current.insert(name.to_string(), value).is_some() {
                    crate::managed::deny();
                    return Err(ExecuteError::HostCancelled);
                }
            }
        }
        let matches = TRUSTED_ENVIRONMENT.get().is_some_and(|trusted| {
            trusted.len() == current.len()
                && trusted.iter().all(|(name, value)| {
                    current.get(name).is_some_and(|actual| {
                        actual.is_some_and(|actual| {
                            actual == crate::executor::substitution_metadata::env_value_to_os_string(value).as_os_str()
                        })
                    })
                })
        });
        if matches {
            Ok(())
        } else {
            crate::managed::deny();
            Err(ExecuteError::HostCancelled)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn launch_environment_rejects_changed_added_and_removed_variables() {
        let trusted = HashMap::from([("LD_PRELOAD".to_string(), "trusted".to_string())]);
        assert!(matches_trusted(&trusted, &[("LD_PRELOAD".into(), "trusted".into()), ("PWD".into(), "/next".into())]));
        assert!(!matches_trusted(&trusted, &[("LD_PRELOAD".into(), "other".into())]));
        assert!(matches_trusted(&trusted, &[("LD_PRELOAD".into(), "trusted".into()), ("CUSTOM".into(), "value".into())]));
        assert!(!matches_trusted(&trusted, &[]));
        assert!(!matches_trusted(&trusted, &[("LD_PRELOAD".into(), "trusted".into()), ("NODE_OPTIONS".into(), "--require=x".into())]));
    }

    #[test]
    fn command_environment_detects_removed_sensitive_value() {
        let mut command = std::process::Command::new("true");
        command.env_clear();
        command.env("LD_PRELOAD", "trusted");
        command.env_remove("LD_PRELOAD");
        assert_eq!(command.get_envs().collect::<Vec<_>>(), vec![(OsStr::new("LD_PRELOAD"), None)]);
        let mut empty = std::process::Command::new("true");
        empty.env_clear();
        assert!(empty.get_envs().next().is_none());
    }
}
