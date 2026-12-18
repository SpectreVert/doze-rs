use std::fs;
use std::path::Path;

use doze::{Procedure, ProcedureError, ProcedureRegistration, Rule};

pub struct Copy;

impl Procedure for Copy {
    fn exec(&mut self, rule: &mut Rule) -> Result<(), ProcedureError> {
        if rule.input_tags().len() != rule.output_tags().len() {
            return Err(ProcedureError::ExecFailed(format!(
                "received unequal amount of input and output artifacts: {} and {}",
                rule.input_tags().len(),
                rule.output_tags().len()
            )));
        }

        for (input, output) in rule.input_tags().iter().zip(rule.output_tags().iter()) {
            // Ensure that the output Path exists.
            if let Some(parent) = Path::new(&output.0).parent() {
                fs::create_dir_all(parent).map_err(|e| {
                    ProcedureError::ExecFailed(format!(
                        "failed to create output directory {}: {e}",
                        parent.display()
                    ))
                })?;
            }
            fs::copy(&input.0, &output.0).map_err(|e| {
                ProcedureError::ExecFailed(format!(
                    "copy failed: {e} input={0} output={1}",
                    input.0, output.0
                ))
            })?;
        }

        Ok(())
    }
}

inventory::submit! {
    ProcedureRegistration {
        id: "utils:copy",
        factory: || Box::new(Copy),
    }
}
