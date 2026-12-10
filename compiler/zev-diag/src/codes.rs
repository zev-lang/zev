#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiagCode {
    pub code: &'static str,
    pub category: &'static str,
    pub title: &'static str,
    pub help: Option<&'static str>,
}

impl DiagCode {
    pub const fn new(code: &'static str, category: &'static str, title: &'static str) -> Self {
        Self {
            code,
            category,
            title,
            help: None,
        }
    }

    pub const fn with_help(mut self, help: &'static str) -> Self {
        self.help = Some(help);
        self
    }
}

// Lexer errors (E00xx)
pub const UNEXPECTED_CHAR: DiagCode =
    DiagCode::new("E0001", "lexer_error", "unexpected character in source");
pub const UNTERMINATED_BLOCK_COMMENT: DiagCode =
    DiagCode::new("E0002", "lexer_error", "unterminated block comment")
        .with_help("Add a closing `*/` to terminate the block comment.");
pub const UNTERMINATED_STRING: DiagCode =
    DiagCode::new("E0003", "lexer_error", "unterminated string literal")
        .with_help("Add a closing `\"` before the end of the string.");
pub const INVALID_CHAR_LITERAL: DiagCode =
    DiagCode::new("E0004", "lexer_error", "invalid character literal")
        .with_help("Character literals must contain a single character or valid escape sequence.");

// Parser errors (E01xx)
pub const EXPECTED_TOP_LEVEL_DECL: DiagCode =
    DiagCode::new("E0101", "syntax_error", "expected top-level declaration");
pub const EXPECTED_FN_BODY: DiagCode =
    DiagCode::new("E0102", "syntax_error", "expected function body");
pub const EXPECTED_TRAIT_NAME: DiagCode =
    DiagCode::new("E0103", "syntax_error", "expected trait name");
pub const UNEXPECTED_TOKEN: DiagCode =
    DiagCode::new("E0104", "syntax_error", "unexpected token");
pub const SYNTAX_ERROR: DiagCode =
    DiagCode::new("E0105", "syntax_error", "syntax error");
pub const EXPECTED_IDENT: DiagCode =
    DiagCode::new("E0106", "syntax_error", "expected identifier");

// Type & ownership errors (E02xx)
pub const UNDEFINED_IDENT: DiagCode =
    DiagCode::new("E0201", "undefined_symbol", "undefined identifier or symbol");
pub const TYPE_MISMATCH: DiagCode =
    DiagCode::new("E0202", "type_mismatch", "mismatched types");
pub const MUTATION_ERROR: DiagCode =
    DiagCode::new("E0203", "mutability_error", "cannot mutate immutable binding or view")
        .with_help("Declare the binding with `var` or pass the parameter with `mut`.");
pub const INTENT_MISMATCH: DiagCode =
    DiagCode::new("E0204", "intent_mismatch", "call-site intent mismatch")
        .with_help("Match the parameter's intent (`mut` or `move`) at the call site.");
pub const USE_AFTER_MOVE: DiagCode =
    DiagCode::new("E0205", "use_after_move", "use of moved value");
pub const TRY_OPERATOR_TYPE: DiagCode =
    DiagCode::new("E0206", "error_propagation", "invalid `?` error propagation")
        .with_help("`?` can only be used inside a function returning `T ! E`.");

// Memory safety & target isolation errors (E03xx)
pub const MEMORY_ESCAPE: DiagCode =
    DiagCode::new("E0301", "memory_escape", "region-scoped reference or view escapes scope");
pub const TARGET_ISOLATION: DiagCode =
    DiagCode::new("E0302", "target_isolation", "invalid operation for hardware target");
pub const UNSAFE_REQUIRED: DiagCode =
    DiagCode::new("E0303", "unsafe_required", "operation requires an `unsafe` block")
        .with_help("Wrap the raw pointer or FFI operation in `unsafe { ... }`.");

// Trait errors (E04xx)
pub const UNKNOWN_TRAIT: DiagCode =
    DiagCode::new("E0401", "unknown_trait", "unknown trait");
pub const MISSING_TRAIT_METHOD: DiagCode =
    DiagCode::new("E0402", "missing_trait_method", "missing required trait method");
pub const TRAIT_SIGNATURE_MISMATCH: DiagCode =
    DiagCode::new("E0403", "trait_signature_mismatch", "trait method signature mismatch");
pub const TRAIT_BOUND_NOT_SATISFIED: DiagCode =
    DiagCode::new("E0404", "trait_bound_not_satisfied", "trait bound not satisfied");

/// Registry of all diagnostic codes in the Zev compiler.
pub const ALL_CODES: &[DiagCode] = &[
    UNEXPECTED_CHAR,
    UNTERMINATED_BLOCK_COMMENT,
    UNTERMINATED_STRING,
    INVALID_CHAR_LITERAL,
    EXPECTED_TOP_LEVEL_DECL,
    EXPECTED_FN_BODY,
    EXPECTED_TRAIT_NAME,
    UNEXPECTED_TOKEN,
    SYNTAX_ERROR,
    EXPECTED_IDENT,
    UNDEFINED_IDENT,
    TYPE_MISMATCH,
    MUTATION_ERROR,
    INTENT_MISMATCH,
    USE_AFTER_MOVE,
    TRY_OPERATOR_TYPE,
    MEMORY_ESCAPE,
    TARGET_ISOLATION,
    UNSAFE_REQUIRED,
    UNKNOWN_TRAIT,
    MISSING_TRAIT_METHOD,
    TRAIT_SIGNATURE_MISMATCH,
    TRAIT_BOUND_NOT_SATISFIED,
];

/// Look up a diagnostic code definition by its code string (e.g. `"E0202"`).
pub fn lookup_code(code: &str) -> Option<&'static DiagCode> {
    ALL_CODES.iter().find(|dc| dc.code == code)
}
