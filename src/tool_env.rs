//! Where the brain's tool finds the service (docs/boundary-api.md, 「Its tool」): the data root's env file, the
//! service's base address and token written into it from the configuration, readable by the user alone and
//! rewritten only where it would change.

use std::path::Path;

pub use bmo_app_settings::Written;

use crate::config::Config;

/// The env file under the data root the tool reads the brain's address and token from.
pub const ENV_FILE: &str = "env/brain.env";

/// The variable naming the brain's base address.
pub const ADDRESS_VARIABLE: &str = "BRAIN_ADDRESS";

/// The variable naming the bearer token the brain takes.
pub const TOKEN_VARIABLE: &str = "BRAIN_TOKEN";

/// The env file written under the data root, where it would change; nothing is written where a value cannot
/// stand in it.
pub fn write_env(config: &Config, data_root: &Path) -> Result<Written, String> {
  bmo_app_settings::write_env(
    data_root,
    ENV_FILE,
    (ADDRESS_VARIABLE, &config.base_address()),
    (TOKEN_VARIABLE, &config.token),
  )
}
