//! Convert explicit ICPC 2025-09 script limits into isolate task units.
use crate::api::Error;
use axum::http::StatusCode;
use serde::Serialize;
use serde_json::Value;

#[derive(Serialize)]
pub(crate) struct ScriptLimits {
    cpu_ms: u64,
    wall_ms: u64,
    memory_kib: u64,
    output_kib: usize,
    processes: u32,
}

impl ScriptLimits {
    pub fn compile(limits: &Value) -> Result<Self, Error> {
        let cpu_ms = value(limits, "compilation_time", 1000, 30_000)?;
        Ok(Self {
            cpu_ms,
            wall_ms: wall_time(cpu_ms, 2)?,
            memory_kib: value(limits, "compilation_memory", 1024, 1_048_576)?,
            output_kib: 65_536,
            processes: 64,
        })
    }

    pub fn checker(limits: &Value) -> Result<Self, Error> {
        let cpu_ms = value(limits, "validation_time", 1000, 5_000)?;
        let output_kib = value(limits, "validation_output", 1024, 65_536)?;
        Ok(Self {
            cpu_ms,
            wall_ms: wall_time(cpu_ms, 3)?,
            memory_kib: value(limits, "validation_memory", 1024, 262_144)?,
            // The isolate runner converts KiB to its capture budget in bytes.
            output_kib: usize::try_from(output_kib)
                .ok()
                .filter(|v| v.checked_mul(1024).is_some())
                .ok_or(INVALID)?,
            processes: 16,
        })
    }
}

const INVALID: Error = Error(
    StatusCode::UNPROCESSABLE_ENTITY,
    "invalid_problem_script_limit",
);

fn value(limits: &Value, field: &str, scale: u64, fallback: u64) -> Result<u64, Error> {
    match limits.get(field) {
        None => Ok(fallback),
        Some(v) => v
            .as_u64()
            .filter(|n| *n > 0)
            .and_then(|n| n.checked_mul(scale))
            .ok_or(INVALID),
    }
}

fn wall_time(cpu_ms: u64, multiplier: u64) -> Result<u64, Error> {
    cpu_ms.checked_mul(multiplier).ok_or(INVALID)
}
