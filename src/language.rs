//! The languages of the server and their tree-sitter languages and queries.

use std::path::Path;
use std::sync::OnceLock;

use tree_sitter::{Language, Parser, Query, Tree};

/// A language that the server parses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Dialect {
    Sas,
    Ds2,
    Casl,
}

/// The compiled queries of a language.
pub struct Queries {
    pub highlights: Query,
    pub folds: Query,
}

impl Dialect {
    /// Returns the dialect of an LSP language identifier such as `sas`, `ds2` or `casl`.
    pub fn from_language_id(id: &str) -> Option<Dialect> {
        match id.to_ascii_lowercase().as_str() {
            "sas" => Some(Dialect::Sas),
            "ds2" => Some(Dialect::Ds2),
            "casl" => Some(Dialect::Casl),
            _ => None,
        }
    }

    /// Returns the dialect of a file from its extension, SAS for every extension except `.ds2` and `.casl`.
    pub fn from_path(path: &Path) -> Dialect {
        path.extension()
            .and_then(|extension| extension.to_str())
            .and_then(Dialect::from_language_id)
            .unwrap_or(Dialect::Sas)
    }

    /// Returns the tree-sitter language.
    pub fn language(self) -> Language {
        match self {
            Dialect::Sas => tree_sitter_sas_lang::LANGUAGE.into(),
            Dialect::Ds2 => tree_sitter_ds2::LANGUAGE.into(),
            Dialect::Casl => tree_sitter_casl::LANGUAGE.into(),
        }
    }

    /// Returns the compiled queries, which are compiled on first use.
    pub fn queries(self) -> &'static Queries {
        static SAS: OnceLock<Queries> = OnceLock::new();
        static DS2: OnceLock<Queries> = OnceLock::new();
        static CASL: OnceLock<Queries> = OnceLock::new();
        let (cell, highlights, folds) = match self {
            Dialect::Sas => (&SAS, tree_sitter_sas_lang::HIGHLIGHTS_QUERY, tree_sitter_sas_lang::FOLDS_QUERY),
            Dialect::Ds2 => (&DS2, tree_sitter_ds2::HIGHLIGHTS_QUERY, tree_sitter_ds2::FOLDS_QUERY),
            Dialect::Casl => (&CASL, tree_sitter_casl::HIGHLIGHTS_QUERY, tree_sitter_casl::FOLDS_QUERY),
        };
        cell.get_or_init(|| {
            let language = self.language();
            Queries {
                highlights: Query::new(&language, highlights).expect("the highlights query compiles"),
                folds: Query::new(&language, folds).expect("the folds query compiles"),
            }
        })
    }

    /// Parses a text, reusing an edited old tree when one is given.
    pub fn parse(self, text: &str, old: Option<&Tree>) -> Tree {
        let mut parser = Parser::new();
        parser.set_language(&self.language()).expect("the grammar has a supported ABI version");
        parser.parse(text, old).expect("a parser with a language and no timeout returns a tree")
    }

    /// Returns the node kind whose text is a program of this dialect inside a SAS program.
    pub fn embedded_node(self) -> Option<&'static str> {
        match self {
            Dialect::Sas => None,
            Dialect::Ds2 => Some("ds2_code"),
            Dialect::Casl => Some("casl_code"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Dialect;

    #[test]
    fn compiles_the_queries_of_every_dialect() {
        for dialect in [Dialect::Sas, Dialect::Ds2, Dialect::Casl] {
            assert!(dialect.queries().highlights.pattern_count() > 0);
        }
    }
}
