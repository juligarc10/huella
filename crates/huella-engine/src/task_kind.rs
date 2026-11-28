//! El tipo de tarea: un arreglo, una funcionalidad y un refactor no se entienden
//! igual, y la revisión tiene que contar cada uno a su manera.
//!
//! - Arreglo: el síntoma, la causa raíz, el arreglo, el test que lo reproduce y
//!   dónde más podría pasar.
//! - Funcionalidad: el caso de uso, sus flujos, los datos y los efectos.
//! - Refactor: qué no cambia (el invariante), qué se movió y los tests que lo
//!   garantizan.
//! - Configuración o dependencias: qué cambia al ejecutar y cómo deshacerlo.
//! - Migración: qué datos toca y si se puede deshacer.
//!
//! Lo declara el agente en el guion; si no, se deduce de la rama y del diff.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskKind {
    Bugfix,
    Feature,
    Refactor,
    Config,
    Migration,
    #[default]
    Other,
}

impl TaskKind {
    pub const ALL: [Self; 6] =
        [Self::Bugfix, Self::Feature, Self::Refactor, Self::Config, Self::Migration, Self::Other];

    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::Bugfix => "bugfix",
            Self::Feature => "feature",
            Self::Refactor => "refactor",
            Self::Config => "config",
            Self::Migration => "migration",
            Self::Other => "other",
        }
    }

    #[must_use]
    pub fn parse(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.code() == code.trim().to_lowercase())
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Bugfix => "un arreglo",
            Self::Feature => "una funcionalidad",
            Self::Refactor => "un refactor",
            Self::Config => "un cambio de configuración o dependencias",
            Self::Migration => "una migración de datos",
            Self::Other => "otro tipo de cambio",
        }
    }

    /// Por el prefijo de la rama (`bugfix/DENMS-1`, `feature/…`).
    #[must_use]
    pub fn from_branch(branch: &str) -> Option<Self> {
        let prefix = branch.split('/').next()?.to_lowercase();
        match prefix.as_str() {
            "bugfix" | "fix" | "hotfix" | "bug" => Some(Self::Bugfix),
            "feature" | "feat" => Some(Self::Feature),
            "refactor" | "refactoring" => Some(Self::Refactor),
            "chore" | "deps" | "config" | "build" | "ci" => Some(Self::Config),
            "migration" | "migrations" | "db" => Some(Self::Migration),
            _ => None,
        }
    }

    /// Por la forma del diff: solo configuración, o migraciones de base de datos.
    #[must_use]
    pub fn from_paths(paths: &[&str]) -> Option<Self> {
        if paths.is_empty() {
            return None;
        }
        let lower: Vec<String> = paths.iter().map(|path| path.to_lowercase()).collect();
        let migration = |path: &String| {
            path.contains("/migration")
                || path.contains("/db/changelog")
                || path.contains("liquibase")
                || path.contains("flyway")
        };
        if lower.iter().any(migration) {
            return Some(Self::Migration);
        }
        let config = |path: &String| {
            const FILES: [&str; 12] = [
                ".yml",
                ".yaml",
                ".properties",
                ".toml",
                ".json",
                ".xml",
                ".gradle",
                ".gradle.kts",
                ".env",
                "dockerfile",
                ".lock",
                ".conf",
            ];
            FILES.iter().any(|ending| path.ends_with(ending)) && !path.contains("/test")
        };
        lower.iter().all(config).then_some(Self::Config)
    }

    /// El tipo de una tarea: el que declaró el agente o, si no, el que se deduce.
    #[must_use]
    pub fn infer(declared: &str, branch: Option<&str>, paths: &[&str]) -> Self {
        Self::parse(declared)
            .filter(|kind| *kind != Self::Other || !declared.trim().is_empty())
            .or_else(|| branch.and_then(Self::from_branch))
            .or_else(|| Self::from_paths(paths))
            .unwrap_or(Self::Feature)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_kind_comes_from_what_was_declared_then_the_branch_then_the_diff() {
        assert_eq!(TaskKind::infer("refactor", Some("feature/X-1"), &[]), TaskKind::Refactor, "lo declarado manda");
        assert_eq!(TaskKind::infer("", Some("bugfix/DENMS-38"), &["src/A.java"]), TaskKind::Bugfix);
        assert_eq!(
            TaskKind::infer("", Some("DENMS-38"), &["pom.xml", "src/main/resources/application.yml"]),
            TaskKind::Config
        );
        assert_eq!(
            TaskKind::infer("", None, &["src/main/resources/db/migration/V3__filtros.sql", "src/A.java"]),
            TaskKind::Migration
        );
        assert_eq!(TaskKind::infer("", None, &["src/A.java"]), TaskKind::Feature, "sin pistas, una funcionalidad");
        assert_eq!(TaskKind::infer("algo", None, &["src/A.java"]), TaskKind::Feature, "un tipo desconocido no vale");
    }
}
