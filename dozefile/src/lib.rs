pub mod yaml;

use std::collections::HashMap;
use std::{default::Default};
use std::str::FromStr;

use serde::{Deserialize, Deserializer};

use doze::{ArtifactSelector, RuleCustom, RuleParameters};

#[derive(Debug)]
pub enum Error {
    Read(String, String), // path, msg
    Parse(String),        // parser msg, includes code loc.
}

#[derive(Debug, Deserialize)]
pub struct Dozefile {
    // vars: HashMap<String, String>,
    pub rules: Vec<RuleSpec>,
}

fn deserialize_custom<'de, D>(
    deserializer: D,
) -> Result<RuleCustom, D::Error>
where
    D: Deserializer<'de>,
{
    HashMap::<String, String>::deserialize(deserializer).map(RuleCustom)
}

fn deserialize_artifact_selector<'d, D>(
    deserializer: D,
) -> Result<ArtifactSelector, D::Error>
where
    D: Deserializer<'d>,
{
    let value = String::deserialize(deserializer)?;

    ArtifactSelector::from_str(&value).map_err(serde::de::Error::custom)
}

#[derive(Default, Debug, Deserialize)]
pub struct RuleParametersSpec {
    #[serde(deserialize_with = "deserialize_artifact_selector")]
    #[serde(default)]
    pub ordered: ArtifactSelector,

    #[serde(default)]
    pub no_output: bool,
}

impl From<RuleParametersSpec> for RuleParameters {
    fn from(value: RuleParametersSpec) -> Self {
        Self {
            ordered: value.ordered,
            no_output: value.no_output,
        }
    }
}


#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuleSpec {
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,

    #[serde(rename = "in", default)]
    pub input_dir: String,
    #[serde(rename = "out", default)]
    pub output_dir: String,

    #[serde(rename = "do")]
    pub proc_id: String,

    pub params: Option<RuleParametersSpec>,

    #[serde(default)]
    #[serde(deserialize_with = "deserialize_custom")]
    pub custom: RuleCustom,
}
