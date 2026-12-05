use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, utoipa::ToSchema)]
pub enum Verdict {
    #[serde(rename = "AC", alias = "accepted", alias = "ok")]
    Accepted,
    #[serde(rename = "WA", alias = "wrong-answer")]
    WrongAnswer,
    #[serde(rename = "TLE", alias = "time-limit", alias = "timelimit")]
    TimeLimit,
    #[serde(rename = "MLE", alias = "memory-limit")]
    MemoryLimit,
    #[serde(rename = "OLE", alias = "output-limit")]
    OutputLimit,
    #[serde(rename = "RTE", alias = "run-error")]
    RuntimeError,
    #[serde(rename = "CE", alias = "compiler-error")]
    CompileError,
    #[serde(rename = "JE", alias = "judge-error", alias = "internal-error")]
    JudgeError,
}

impl Verdict {
    pub fn code(self) -> &'static str {
        match self {
            Self::Accepted => "AC",
            Self::WrongAnswer => "WA",
            Self::TimeLimit => "TLE",
            Self::MemoryLimit => "MLE",
            Self::OutputLimit => "OLE",
            Self::RuntimeError => "RTE",
            Self::CompileError => "CE",
            Self::JudgeError => "JE",
        }
    }
}
