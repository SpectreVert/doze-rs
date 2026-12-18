use std::collections::HashMap;
use std::fmt;
use std::path::Path;

use crate::artifact::{Artifact, ArtifactTag};
use crate::procedure::{ProcedureId, Registry};
use crate::rule::{Rule, RuleCustom, RuleParameters};

#[derive(Debug)]
pub enum RuleValidationError {
    DuplicateOutput(ArtifactTag),
    DuplicateRule(String),
    NoInputs,
    NoOutputs,
    ProcedureNotFound(String),
}

impl fmt::Display for RuleValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RuleValidationError::DuplicateOutput(tag) => {
                write!(f, "artifact ({}) was registered twice as an output", tag.0)
            }
            RuleValidationError::DuplicateRule(checksum) => {
                write!(f, "rule [{}] already exists with the same data", checksum)
            }
            RuleValidationError::NoInputs => write!(f, "no inputs provided"),
            RuleValidationError::NoOutputs => write!(f, "no outputs provided"),
            RuleValidationError::ProcedureNotFound(id) => write!(f, "procedure not found: {}", id),
        }
    }
}

pub struct Graph {
    pub(crate) rules: HashMap<String, Rule>,
    pub(crate) artifacts: HashMap<ArtifactTag, Artifact>,
    // varables: Vec<Variables>,
}

impl Graph {
    pub fn new() -> Self {
        Self {
            rules: HashMap::new(),
            artifacts: HashMap::new(),
        }
    }

    /// Adds a Rule to the Graph, after doing some sanity checks.
    /// This function does not read the contents of the Rule fields (for example `params`).
    #[allow(clippy::too_many_arguments)] // @cleanliness
    pub fn adopt_rule(
        &mut self,
        inputs: Vec<String>,
        outputs: Vec<String>,
        input_dir: String,
        output_dir: String,
        proc_id: ProcedureId,
        params: RuleParameters,
        custom: RuleCustom,
        registry: &Registry,
    ) -> Result<String, RuleValidationError> {
        let _span = tracing::debug_span!("adopt_rule").entered();

        if inputs.is_empty() {
            return Err(RuleValidationError::NoInputs);
        }
        if outputs.is_empty() {
            return Err(RuleValidationError::NoOutputs);
        }
        if !registry.contains(&proc_id.0) {
            return Err(RuleValidationError::ProcedureNotFound(proc_id.0.clone()));
        }

        let input_tags: Vec<ArtifactTag> = inputs
            .into_iter()
            .map(|tag| {
                ArtifactTag(
                    Path::new(&input_dir)
                        .join(tag)
                        .to_string_lossy()
                        .into_owned(),
                )
            })
            .collect();
        let output_tags: Vec<ArtifactTag> = outputs
            .into_iter()
            .map(|tag| {
                ArtifactTag(
                    Path::new(&output_dir)
                        .join(tag)
                        .to_string_lossy()
                        .into_owned(),
                )
            })
            .collect();

        for tag in &output_tags {
            if self
                .artifacts
                .get(tag)
                .and_then(|a| a.creator.as_ref())
                .is_some()
            {
                return Err(RuleValidationError::DuplicateOutput(tag.clone()));
            }
        }

        let mut rule = Rule::new(input_tags, output_tags, proc_id, params, custom);
        let checksum = rule.checksum().to_string();

        if self.rules.contains_key(&checksum) {
            return Err(RuleValidationError::DuplicateRule(checksum));
        }

        for tag in &rule.input_tags {
            self.artifacts
                .entry(tag.clone())
                .or_insert_with(|| Artifact::new(tag.clone()))
                .consumers
                .push(checksum.clone());
        }
        for tag in &rule.output_tags {
            self.artifacts
                .entry(tag.clone())
                .or_insert_with(|| Artifact::new(tag.clone()))
                .creator = Some(checksum.clone());
        }

        tracing::debug!(
            id = checksum,
            input_tags = ?rule.input_tags,
            output_tags = ?rule.output_tags,
            proc = ?rule.proc_id,
            params = ?rule.params,
            custom = ?rule.custom,
            "rule registered");
        self.rules.insert(checksum.clone(), rule);
        Ok(checksum)
    }

    /// Get the Artifacts of a Dozefile that don't have a creator rule.
    pub fn primordial_artifacts(&self) -> impl Iterator<Item = &ArtifactTag> {
        self.artifacts
            .values()
            .filter(|a| a.creator.is_none())
            .map(|a| &a.tag)
    }
}

impl Default for Graph {
    fn default() -> Self {
        Self::new()
    }
}
