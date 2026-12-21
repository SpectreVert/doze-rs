use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::fs;
use std::str;

use md5::{Digest, Md5};

use crate::{ArtifactTag, ProcedureError, ProcedureId, Registry};

// pub enum ArtifactSelector {
//     Inputs,
//     Outputs,
//     Both,
//     None,
// }
// pub struct RuleOptions {
//     pub ordered: ArtifactSelector,
//     pub grouped: ArtifactSelector,
// }

#[derive(Debug)]
pub enum RuleError {
    Procedure(ProcedureError),
    SourceReadFailed(String, String),
    OutputRemovalFailed(String, String),
}

impl fmt::Display for RuleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RuleError::Procedure(e) => write!(f, "{e}"),
            RuleError::SourceReadFailed(tag, msg) => {
                write!(f, "could not open artifact ({tag}) for reading: {msg}")
            }
            RuleError::OutputRemovalFailed(tag, msg) => {
                write!(f, "could not remove previous output ({tag}): {msg}")
            }
        }
    }
}

impl Error for RuleError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            RuleError::Procedure(e) => Some(e),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(u8)]
pub enum ArtifactSelector {
    #[default]
    None,
    Both,
    Inputs,
    Outputs,
}

/// Required by the `dozefile` crate to deserialize the enum into various structs.
impl str::FromStr for ArtifactSelector {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        // @robustness: do we know if the fields always come in lower case?
        match s {
            "none" => Ok(Self::None),
            "both" => Ok(Self::Both),
            "inputs" => Ok(Self::Inputs),
            "outputs" => Ok(Self::Outputs),
            _ => Err(format!("ArtifactSelector value unknown: {s}")),
        }
    }
}

#[derive(Debug, Default)]
pub struct RuleCustom(pub BTreeMap<String, String>);

#[derive(Debug)]
pub struct RuleParameters {
    /// Order Artifacts alphabetically.
    /// This ensures that Rules declaring the same Artifacts but in different orders
    /// are considered duplicates. Also ensures that one Rule with the same Artifacts
    /// but in a different order is not interpreted as a different Rule.
    /// Default: `None`
    pub ordered: ArtifactSelector,

    /// Indicates that this Rule produces no Outputs.
    /// Default: `false` (see bool Default impl)
    pub no_output: bool,
}

pub struct Rule {
    pub(crate) input_tags: Vec<ArtifactTag>,
    pub(crate) output_tags: Vec<ArtifactTag>,
    pub(crate) proc_id: ProcedureId,
    pub(crate) params: RuleParameters,
    pub(crate) custom: RuleCustom,

    checksum: String,
}

impl Rule {
    pub fn input_tags(&self) -> &[ArtifactTag] {
        &self.input_tags
    }

    pub fn output_tags(&self) -> &[ArtifactTag] {
        &self.output_tags
    }

    pub fn custom_fields(&self) -> &RuleCustom {
        &self.custom
    }

    pub(crate) fn new(
        mut input_tags: Vec<ArtifactTag>,
        mut output_tags: Vec<ArtifactTag>,
        proc_id: ProcedureId,
        params: RuleParameters,
        custom: RuleCustom,
    ) -> Self {
        if params.ordered == ArtifactSelector::Both || params.ordered == ArtifactSelector::Inputs {
            input_tags.sort();
        }
        if params.ordered == ArtifactSelector::Both || params.ordered == ArtifactSelector::Outputs {
            output_tags.sort();
        }
        Self {
            input_tags,
            output_tags,
            proc_id,
            params,
            custom,
            checksum: String::new(),
        }
    }

    pub(crate) fn checksum(&mut self) -> &str {
        if !self.checksum.is_empty() {
            return &self.checksum;
        }

        let mut hasher = Md5::new();

        // input and outputs Tags
        // input_dir and output_dir are already encoded in input and output tags.
        for tag in &self.input_tags {
            hasher.update(tag.0.as_bytes());
        }
        for tag in &self.output_tags {
            hasher.update(tag.0.as_bytes());
        }

        // proc_id
        hasher.update(self.proc_id.0.as_bytes());

        // params
        hasher.update([self.params.ordered as u8]);
        hasher.update([self.params.no_output as u8]);

        // custom
        for (key, value) in self.custom.0.iter() {
            hasher.update(key);
            hasher.update(value);
        }

        self.checksum = hex::encode(hasher.finalize());
        &self.checksum
    }

    pub(crate) fn source_checksum(&self) -> Result<String, RuleError> {
        let mut hasher = Md5::new();
        for tag in &self.input_tags {
            let content = fs::read(&tag.0)
                .map_err(|e| RuleError::SourceReadFailed(tag.0.clone(), e.to_string()))?;
            hasher.update(&content);
        }
        Ok(hex::encode(hasher.finalize()))
    }

    pub(crate) fn execute(&mut self, registry: &Registry) -> Result<(), RuleError> {
        let mut proc = registry
            .create(&self.proc_id.0)
            .map_err(RuleError::Procedure)?;

        // Remove previous outputs so the Procedure always creates fresh files. An existing output
        // may be a hardlink into the cache, and writing to it in place would corrupt the cache.
        for tag in &self.output_tags {
            match fs::remove_file(&tag.0) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(RuleError::OutputRemovalFailed(tag.0.clone(), e.to_string())),
            }
        }

        proc.exec(self).map_err(RuleError::Procedure)?;
        tracing::debug!(
            proc_id = %self.proc_id.0,
            input_tags = ?self.input_tags,
            output_tags = ?self.output_tags,
            "executed Procedure on Rule",
        );

        Ok(())
    }
}
