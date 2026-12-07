#![allow(dead_code)]

pub mod ast;
pub mod ctfe;
pub mod fmt;
pub mod lexer;
pub mod loader;
pub mod parser;
pub mod token;

pub use fmt::format_program;
pub use lexer::Lexer;
pub use loader::{load_program_from_source, load_program_with_deps, load_program_with_imports};
pub use parser::Parser;
pub use token::{Keyword, Token, TokenKind};

#[cfg(test)]
mod tests;
