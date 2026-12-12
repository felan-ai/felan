use std::collections::HashSet;

use felan_protocol::{Operation, parse_named};
use serde_json::Value;

use crate::{Error, Result};

pub fn setup_status_operation(operations: &[String]) -> Operation {
    if operations
        .iter()
        .any(|op| op == Operation::HostSetupStatus.as_str())
    {
        Operation::HostSetupStatus
    } else {
        Operation::HostSetupCatalog
    }
}

pub fn validate_setup_status(value: &Value) -> Result<()> {
    let status = parse_named("SetupStatusSchema", value)?;
    for key in ["providers", "dependencies"] {
        let mut ids = HashSet::new();
        if status[key]
            .as_array()
            .into_iter()
            .flatten()
            .any(|row| !ids.insert(row["id"].as_str()))
        {
            return Err(Error::new(
                "invalid_request",
                "Duplicate setup catalog IDs.",
            ));
        }
    }
    Ok(())
}
