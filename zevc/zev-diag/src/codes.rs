#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiagCode {
    pub code: &'static str,
    pub category: &'static str,
}

// Lexer errors (E00xx)
pub const UNEXPECTED_CHAR: DiagCode = DiagCode {
    code: "E0001",
    category: "lexer_error",
};
pub const UNTERMINATED_BLOCK_COMMENT: DiagCode = DiagCode {
    code: "E0002",
    category: "lexer_error",
};
pub const UNTERMINATED_STRING: DiagCode = DiagCode {
    code: "E0003",
    category: "lexer_error",
};
pub const INVALID_CHAR_LITERAL: DiagCode = DiagCode {
    code: "E0004",
    category: "lexer_error",
};

// Parser errors (E01xx)
pub const EXPECTED_TOP_LEVEL_DECL: DiagCode = DiagCode {
    code: "E0101",
    category: "syntax_error",
};
pub const EXPECTED_FN_BODY: DiagCode = DiagCode {
    code: "E0102",
    category: "syntax_error",
};
pub const EXPECTED_TRAIT_NAME: DiagCode = DiagCode {
    code: "E0103",
    category: "syntax_error",
};
pub const UNEXPECTED_TOKEN: DiagCode = DiagCode {
    code: "E0104",
    category: "syntax_error",
};
pub const SYNTAX_ERROR: DiagCode = DiagCode {
    code: "E0105",
    category: "syntax_error",
};
pub const EXPECTED_IDENT: DiagCode = DiagCode {
    code: "E0106",
    category: "syntax_error",
};

// Type & ownership errors (E02xx)
pub const UNDEFINED_IDENT: DiagCode = DiagCode {
    code: "E0201",
    category: "undefined_symbol",
};
pub const TYPE_MISMATCH: DiagCode = DiagCode {
    code: "E0202",
    category: "type_mismatch",
};
pub const MUTATION_ERROR: DiagCode = DiagCode {
    code: "E0203",
    category: "mutability_error",
};
pub const INTENT_MISMATCH: DiagCode = DiagCode {
    code: "E0204",
    category: "intent_mismatch",
};
pub const USE_AFTER_MOVE: DiagCode = DiagCode {
    code: "E0205",
    category: "use_after_move",
};
pub const TRY_OPERATOR_TYPE: DiagCode = DiagCode {
    code: "E0206",
    category: "error_propagation",
};

// Memory safety & target isolation errors (E03xx)
pub const MEMORY_ESCAPE: DiagCode = DiagCode {
    code: "E0301",
    category: "memory_escape",
};
pub const TARGET_ISOLATION: DiagCode = DiagCode {
    code: "E0302",
    category: "target_isolation",
};
pub const UNSAFE_REQUIRED: DiagCode = DiagCode {
    code: "E0303",
    category: "unsafe_required",
};

// Trait errors (E04xx)
pub const UNKNOWN_TRAIT: DiagCode = DiagCode {
    code: "E0401",
    category: "unknown_trait",
};
pub const MISSING_TRAIT_METHOD: DiagCode = DiagCode {
    code: "E0402",
    category: "missing_trait_method",
};
pub const TRAIT_SIGNATURE_MISMATCH: DiagCode = DiagCode {
    code: "E0403",
    category: "trait_signature_mismatch",
};
pub const TRAIT_BOUND_NOT_SATISFIED: DiagCode = DiagCode {
    code: "E0404",
    category: "trait_bound_not_satisfied",
};
