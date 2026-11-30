use std::path::PathBuf;
use thiserror::Error;

/// Severity of a shader diagnostic item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticSeverity {
    Error,
    Warning,
    Hint,
}

/// Structured line/column diagnostic produced by metadata parsing, control parsing,
/// `naga` validation, or GPU driver compilation.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ShaderDiagnostic {
    pub severity: DiagnosticSeverity,
    pub message: String,
    pub line: Option<u32>,
    pub column: Option<u32>,
}

impl ShaderDiagnostic {
    #[must_use]
    pub fn error(message: impl Into<String>, line: Option<u32>, column: Option<u32>) -> Self {
        Self {
            severity: DiagnosticSeverity::Error,
            message: message.into(),
            line,
            column,
        }
    }

    #[must_use]
    pub fn warning(message: impl Into<String>, line: Option<u32>, column: Option<u32>) -> Self {
        Self {
            severity: DiagnosticSeverity::Warning,
            message: message.into(),
            line,
            column,
        }
    }

    #[must_use]
    pub fn hint(message: impl Into<String>) -> Self {
        Self {
            severity: DiagnosticSeverity::Hint,
            message: message.into(),
            line: None,
            column: None,
        }
    }
}

impl std::fmt::Display for ShaderDiagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (self.line, self.column) {
            (Some(l), Some(c)) => write!(f, "{l}:{c}: {}", self.message),
            (Some(l), None) => write!(f, "line {l}: {}", self.message),
            _ => write!(f, "{}", self.message),
        }
    }
}

/// Domain errors returned by `boxxy-shaders`.
#[derive(Debug, Error)]
pub enum ShaderError {
    #[error("Shader source exceeds maximum size ({actual} bytes > {max} bytes)")]
    SourceTooLarge { actual: usize, max: usize },

    #[error("Invalid shader path '{path}': {reason}")]
    InvalidPath { path: PathBuf, reason: String },

    #[error("Failed to read shader '{path}': {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("Invalid `/*! boxxy-shader */` metadata header: {0}")]
    MetadataParse(String),

    #[error("Invalid `// control` declaration at line {line}: {message}")]
    ControlParse { line: u32, message: String },

    #[error("GLSL parse failed: {summary}")]
    GlslParse {
        summary: String,
        diagnostics: Vec<ShaderDiagnostic>,
    },

    #[error("Shader validation failed: {summary}")]
    Validation {
        summary: String,
        diagnostics: Vec<ShaderDiagnostic>,
    },

    #[error("GLSL codegen failed: {0}")]
    Codegen(String),

    #[error("GPU shader compilation failed: {0}")]
    GpuCompile(String),

    #[error("Channel asset error: {0}")]
    Asset(#[from] boxxy_assets::AssetError),
}
