use std::process::Command;

use doze::{Procedure, ProcedureError, ProcedureRegistration, Rule};

pub struct UnsafeShell;

impl Procedure for UnsafeShell {
    fn exec(&mut self, rule: &mut Rule) -> Result<(), ProcedureError> {
        let custom = &rule.custom_fields().0;

        if custom.is_empty() {
            return Err(ProcedureError::ExecFailed(String::from(
                "custom fields required: `shell` and `cmd` missing",
            )));
        }

        let shell = match custom.get("shell") {
            Some(shell) => shell,
            None => {
                return Err(ProcedureError::ExecFailed(String::from(
                    "custom field required: `shell` missing",
                )))
            }
        };

        let cmd = match custom.get("cmd") {
            Some(cmd) => cmd,
            None => {
                return Err(ProcedureError::ExecFailed(String::from(
                    "custom field required: `cmd` missing",
                )))
            }
        };

        let shell = match shell.as_str() {
            "bash" => "/bin/bash",
            unknown => {
                return Err(ProcedureError::ExecFailed(format!(
                    "custom field required: unknown shell {unknown}"
                )))
            }
        };

        let _output = Command::new(shell)
            .arg("-c") // required for bash, not sure about other shells.
            .arg(cmd)
            .output()
            .map_err(|e| ProcedureError::ExecFailed(format!("failed to start Command: {e}")))?;

        Ok(())
    }
}

inventory::submit! {
    ProcedureRegistration {
        id: "utils:unsafe_shell",
        factory: || Box::new(UnsafeShell),
    }
}
