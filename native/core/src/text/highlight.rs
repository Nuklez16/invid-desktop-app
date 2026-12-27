//! Colours for a code block, by the language written after its opening
//! fence: [`highlight`] cuts the code into the stretches a reader tells
//! apart (keywords, strings, comments…) for the languages Discord colours,
//! under the names people type for them there.
//!
//! This reads code well enough to colour it, not to compile it: most
//! languages are one row of a table ([`Rules`]) read by one scanner, and
//! those that are not lists of words have a small scanner of their own.
//! Every scanner only moves forward, so any text is read in linear time, and
//! what makes no sense in the language is left plain.
use std::ops::Range;

/// What a stretch of code is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Token {
    Keyword,
    String,
    Number,
    Comment,
    /// A function, a variable with a mark of its own (`$x`), a key, a
    /// property or an attribute.
    Name,
    Type,
    /// A line a diff adds.
    Added,
    /// A line a diff takes away.
    Removed,
    /// A title, a section or a diff's place in its file.
    Heading,
}

/// The coloured stretches of `code` in the language called `lang`, as byte
/// ranges in order that never overlap. What is in none of them is plain, and
/// so is all of a language not known here.
pub fn highlight(lang: &str, code: &str) -> Vec<(Range<usize>, Token)> {
    let mut scan = Scan {
        text: code,
        at: 0,
        out: Vec::new(),
    };
    match language(lang) {
        Some(Language::Words(rules)) => scan.words(rules),
        Some(Language::Own(read)) => read(&mut scan),
        None => {}
    }
    scan.out
}

enum Language {
    Words(&'static Rules),
    Own(fn(&mut Scan)),
}

/// The language a fence names. Discord reads the names whatever their case.
fn language(name: &str) -> Option<Language> {
    use Language::{Own, Words};
    Some(match name.to_ascii_lowercase().as_str() {
        "asciidoc" | "adoc" => Own(asciidoc),
        "autohotkey" | "ahk" => Words(&AUTOHOTKEY),
        "bash" | "sh" | "shell" | "zsh" => Words(&BASH),
        "coffeescript" | "coffee" => Words(&COFFEESCRIPT),
        "cpp" | "c" | "c++" | "h" | "h++" | "hpp" | "cc" | "cxx" | "hxx" => Words(&CPP),
        "cs" | "csharp" | "c#" => Words(&CSHARP),
        "css" => Own(css),
        "diff" | "patch" => Own(diff),
        "fix" => Own(fix),
        "glsl" => Words(&GLSL),
        "go" | "golang" => Words(&GO),
        "ini" | "toml" => Own(ini),
        "java" => Words(&JAVA),
        "js" | "javascript" | "jsx" | "mjs" | "cjs" | "ts" | "typescript" | "tsx" => {
            Words(&JAVASCRIPT)
        }
        "json" | "jsonc" | "json5" => Own(json),
        "md" | "markdown" | "mkd" => Own(markdown),
        "ml" | "ocaml" => Words(&OCAML),
        "powershell" | "ps1" | "pwsh" => Words(&POWERSHELL),
        "prolog" => Words(&PROLOG),
        "ps" | "postscript" => Words(&POSTSCRIPT),
        "py" | "python" => Words(&PYTHON),
        "rs" | "rust" => Words(&RUST),
        "sql" => Words(&SQL),
        "tex" | "latex" => Own(tex),
        "xl" => Words(&XL),
        "xml" | "html" | "xhtml" | "svg" | "rss" | "plist" => Own(xml),
        "yaml" | "yml" => Own(yaml),
        _ => return None,
    })
}

// ---- Languages that are lists of words ----------------------------------------

/// How a string is written.
struct Quote {
    open: &'static str,
    close: &'static str,
    /// What keeps the character after it from closing the string.
    escape: Option<u8>,
    /// It may run over several lines; otherwise it ends with its line.
    lines: bool,
}

const fn quote(open: &'static str, close: &'static str, escape: Option<u8>, lines: bool) -> Quote {
    Quote {
        open,
        close,
        escape,
        lines,
    }
}

const BACKSLASH: Option<u8> = Some(b'\\');
const DOUBLE: Quote = quote("\"", "\"", BACKSLASH, false);
const SINGLE: Quote = quote("'", "'", BACKSLASH, false);

struct Rules {
    keywords: &'static [&'static str],
    types: &'static [&'static str],
    /// Its words mean the same in any case.
    any_case: bool,
    /// What starts a comment up to the end of the line.
    comment: &'static [&'static str],
    /// A comment's two ends.
    block: &'static [(&'static str, &'static str)],
    /// Tried in order: longer ones first.
    quotes: &'static [Quote],
    /// `'x'` is a character and `'x` is not a string (Rust, OCaml).
    characters: bool,
    /// What a word that starts with a capital is.
    capitals: Option<Token>,
    /// `word(` is a function.
    calls: bool,
    /// `#word` at the start of a line is for the preprocessor.
    directives: bool,
    /// The marks that make the word after them a name: `$x`, `@x`, `/x`.
    marks: &'static [u8],
    /// `-` is part of a word (`Get-Item`).
    dashes: bool,
    /// A comment only starts after a space (`$#` and `a#b` are not one).
    apart: bool,
}

const PLAIN: Rules = Rules {
    keywords: &[],
    types: &[],
    any_case: false,
    comment: &[],
    block: &[],
    quotes: &[DOUBLE, SINGLE],
    characters: false,
    capitals: None,
    calls: true,
    directives: false,
    marks: &[],
    dashes: false,
    apart: false,
};

const SLASHES: &[(&str, &str)] = &[("/*", "*/")];

static AUTOHOTKEY: Rules = Rules {
    keywords: &[
        "break",
        "byref",
        "case",
        "catch",
        "class",
        "continue",
        "else",
        "exit",
        "exitapp",
        "extends",
        "false",
        "finally",
        "for",
        "global",
        "gosub",
        "goto",
        "if",
        "ifequal",
        "ifexist",
        "ifwinactive",
        "ifwinexist",
        "in",
        "local",
        "loop",
        "new",
        "return",
        "static",
        "switch",
        "this",
        "throw",
        "true",
        "try",
        "until",
        "while",
    ],
    types: &[
        "click",
        "controlsend",
        "gui",
        "hotkey",
        "mousemove",
        "msgbox",
        "run",
        "send",
        "sendinput",
        "setbatchlines",
        "setkeydelay",
        "settimer",
        "sleep",
        "tooltip",
        "winactivate",
        "winwait",
    ],
    any_case: true,
    comment: &[";"],
    block: SLASHES,
    quotes: &[quote("\"", "\"", Some(b'`'), false)],
    directives: true,
    apart: true,
    ..PLAIN
};

static BASH: Rules = Rules {
    keywords: &[
        "break", "case", "continue", "declare", "do", "done", "elif", "else", "esac", "eval",
        "exec", "exit", "export", "fi", "for", "function", "if", "in", "local", "readonly",
        "return", "select", "set", "shift", "source", "then", "trap", "unset", "until", "while",
    ],
    types: &[
        "alias", "apt", "awk", "cat", "cd", "chmod", "cp", "curl", "docker", "echo", "find", "git",
        "grep", "kill", "ls", "make", "mkdir", "mv", "npm", "printf", "pwd", "read", "rm", "sed",
        "ssh", "sudo", "tar", "test", "touch", "wget",
    ],
    comment: &["#"],
    quotes: &[
        quote("\"", "\"", BACKSLASH, true),
        quote("'", "'", None, true),
    ],
    marks: b"$",
    dashes: true,
    apart: true,
    ..PLAIN
};

static COFFEESCRIPT: Rules = Rules {
    keywords: &[
        "and",
        "break",
        "by",
        "catch",
        "class",
        "continue",
        "delete",
        "do",
        "else",
        "extends",
        "false",
        "finally",
        "for",
        "if",
        "in",
        "instanceof",
        "is",
        "isnt",
        "loop",
        "new",
        "no",
        "not",
        "null",
        "of",
        "off",
        "on",
        "or",
        "own",
        "return",
        "super",
        "switch",
        "then",
        "this",
        "throw",
        "true",
        "try",
        "typeof",
        "undefined",
        "unless",
        "until",
        "when",
        "while",
        "yes",
        "yield",
    ],
    comment: &["#"],
    block: &[("###", "###")],
    quotes: &[
        quote("\"\"\"", "\"\"\"", BACKSLASH, true),
        quote("'''", "'''", BACKSLASH, true),
        quote("\"", "\"", BACKSLASH, true),
        quote("'", "'", BACKSLASH, true),
    ],
    capitals: Some(Token::Type),
    marks: b"@",
    ..PLAIN
};

static CPP: Rules = Rules {
    keywords: &[
        "alignas",
        "alignof",
        "auto",
        "break",
        "case",
        "catch",
        "class",
        "concept",
        "const",
        "consteval",
        "constexpr",
        "const_cast",
        "continue",
        "co_await",
        "co_return",
        "co_yield",
        "decltype",
        "default",
        "delete",
        "do",
        "dynamic_cast",
        "else",
        "enum",
        "explicit",
        "extern",
        "false",
        "final",
        "for",
        "friend",
        "goto",
        "if",
        "inline",
        "mutable",
        "namespace",
        "new",
        "noexcept",
        "nullptr",
        "NULL",
        "operator",
        "override",
        "private",
        "protected",
        "public",
        "register",
        "reinterpret_cast",
        "requires",
        "return",
        "sizeof",
        "static",
        "static_assert",
        "static_cast",
        "struct",
        "switch",
        "template",
        "this",
        "throw",
        "true",
        "try",
        "typedef",
        "typeid",
        "typename",
        "union",
        "using",
        "virtual",
        "volatile",
        "while",
    ],
    types: &[
        "bool",
        "char",
        "char16_t",
        "char32_t",
        "char8_t",
        "double",
        "float",
        "int",
        "int16_t",
        "int32_t",
        "int64_t",
        "int8_t",
        "long",
        "map",
        "ptrdiff_t",
        "set",
        "shared_ptr",
        "short",
        "signed",
        "size_t",
        "std",
        "string",
        "uint16_t",
        "uint32_t",
        "uint64_t",
        "uint8_t",
        "unique_ptr",
        "unsigned",
        "vector",
        "void",
        "wchar_t",
    ],
    comment: &["//"],
    block: SLASHES,
    directives: true,
    ..PLAIN
};

static CSHARP: Rules = Rules {
    keywords: &[
        "abstract",
        "as",
        "async",
        "await",
        "base",
        "break",
        "case",
        "catch",
        "checked",
        "class",
        "const",
        "continue",
        "default",
        "delegate",
        "do",
        "else",
        "enum",
        "event",
        "explicit",
        "extern",
        "false",
        "finally",
        "fixed",
        "for",
        "foreach",
        "from",
        "get",
        "goto",
        "if",
        "implicit",
        "in",
        "init",
        "interface",
        "internal",
        "is",
        "lock",
        "nameof",
        "namespace",
        "new",
        "null",
        "operator",
        "out",
        "override",
        "params",
        "partial",
        "private",
        "protected",
        "public",
        "readonly",
        "record",
        "ref",
        "return",
        "sealed",
        "select",
        "set",
        "sizeof",
        "static",
        "struct",
        "switch",
        "this",
        "throw",
        "true",
        "try",
        "typeof",
        "unchecked",
        "unsafe",
        "using",
        "virtual",
        "volatile",
        "when",
        "where",
        "while",
        "yield",
    ],
    types: &[
        "bool", "byte", "char", "decimal", "double", "dynamic", "float", "int", "long", "nint",
        "object", "sbyte", "short", "string", "uint", "ulong", "ushort", "var", "void",
    ],
    comment: &["//"],
    block: SLASHES,
    quotes: &[
        quote("\"\"\"", "\"\"\"", None, true),
        quote("$@\"", "\"", None, true),
        quote("@\"", "\"", None, true),
        quote("$\"", "\"", BACKSLASH, false),
        DOUBLE,
        SINGLE,
    ],
    capitals: Some(Token::Type),
    directives: true,
    ..PLAIN
};

static GLSL: Rules = Rules {
    keywords: &[
        "attribute",
        "break",
        "buffer",
        "case",
        "centroid",
        "const",
        "continue",
        "default",
        "discard",
        "do",
        "else",
        "false",
        "flat",
        "for",
        "highp",
        "if",
        "in",
        "inout",
        "invariant",
        "layout",
        "lowp",
        "mediump",
        "noperspective",
        "out",
        "patch",
        "precision",
        "return",
        "sample",
        "shared",
        "smooth",
        "struct",
        "subroutine",
        "switch",
        "true",
        "uniform",
        "varying",
        "while",
    ],
    types: &[
        "bool",
        "bvec2",
        "bvec3",
        "bvec4",
        "double",
        "dvec2",
        "dvec3",
        "dvec4",
        "float",
        "image2D",
        "int",
        "ivec2",
        "ivec3",
        "ivec4",
        "mat2",
        "mat3",
        "mat4",
        "sampler2D",
        "sampler2DArray",
        "sampler2DShadow",
        "sampler3D",
        "samplerCube",
        "uint",
        "uvec2",
        "uvec3",
        "uvec4",
        "vec2",
        "vec3",
        "vec4",
        "void",
    ],
    comment: &["//"],
    block: SLASHES,
    quotes: &[],
    directives: true,
    ..PLAIN
};

static GO: Rules = Rules {
    keywords: &[
        "break",
        "case",
        "chan",
        "const",
        "continue",
        "default",
        "defer",
        "else",
        "fallthrough",
        "false",
        "for",
        "func",
        "go",
        "goto",
        "if",
        "import",
        "interface",
        "iota",
        "map",
        "nil",
        "package",
        "range",
        "return",
        "select",
        "struct",
        "switch",
        "true",
        "type",
        "var",
    ],
    types: &[
        "any",
        "bool",
        "byte",
        "complex128",
        "complex64",
        "error",
        "float32",
        "float64",
        "int",
        "int16",
        "int32",
        "int64",
        "int8",
        "rune",
        "string",
        "uint",
        "uint16",
        "uint32",
        "uint64",
        "uint8",
        "uintptr",
    ],
    comment: &["//"],
    block: SLASHES,
    quotes: &[DOUBLE, SINGLE, quote("`", "`", None, true)],
    ..PLAIN
};

static JAVA: Rules = Rules {
    keywords: &[
        "abstract",
        "assert",
        "break",
        "case",
        "catch",
        "class",
        "continue",
        "default",
        "do",
        "else",
        "enum",
        "extends",
        "false",
        "final",
        "finally",
        "for",
        "if",
        "implements",
        "import",
        "instanceof",
        "interface",
        "native",
        "new",
        "null",
        "package",
        "permits",
        "private",
        "protected",
        "public",
        "record",
        "return",
        "sealed",
        "static",
        "strictfp",
        "super",
        "switch",
        "synchronized",
        "this",
        "throw",
        "throws",
        "transient",
        "true",
        "try",
        "volatile",
        "while",
        "yield",
    ],
    types: &[
        "boolean", "byte", "char", "double", "float", "int", "long", "short", "var", "void",
    ],
    comment: &["//"],
    block: SLASHES,
    quotes: &[quote("\"\"\"", "\"\"\"", BACKSLASH, true), DOUBLE, SINGLE],
    capitals: Some(Token::Type),
    marks: b"@",
    ..PLAIN
};

static JAVASCRIPT: Rules = Rules {
    keywords: &[
        "abstract",
        "as",
        "async",
        "await",
        "break",
        "case",
        "catch",
        "class",
        "const",
        "continue",
        "debugger",
        "declare",
        "default",
        "delete",
        "do",
        "else",
        "enum",
        "export",
        "extends",
        "false",
        "finally",
        "for",
        "from",
        "function",
        "get",
        "if",
        "implements",
        "import",
        "in",
        "instanceof",
        "interface",
        "keyof",
        "let",
        "namespace",
        "new",
        "null",
        "of",
        "private",
        "protected",
        "public",
        "readonly",
        "return",
        "satisfies",
        "set",
        "static",
        "super",
        "switch",
        "this",
        "throw",
        "true",
        "try",
        "type",
        "typeof",
        "undefined",
        "var",
        "void",
        "while",
        "with",
        "yield",
    ],
    types: &[
        "any", "bigint", "boolean", "never", "number", "object", "string", "symbol", "unknown",
    ],
    comment: &["//"],
    block: SLASHES,
    quotes: &[DOUBLE, SINGLE, quote("`", "`", BACKSLASH, true)],
    capitals: Some(Token::Type),
    marks: b"@",
    ..PLAIN
};

static OCAML: Rules = Rules {
    keywords: &[
        "and",
        "as",
        "assert",
        "begin",
        "class",
        "constraint",
        "do",
        "done",
        "downto",
        "else",
        "end",
        "exception",
        "external",
        "false",
        "for",
        "fun",
        "function",
        "functor",
        "if",
        "in",
        "include",
        "inherit",
        "initializer",
        "lazy",
        "let",
        "match",
        "method",
        "module",
        "mutable",
        "new",
        "object",
        "of",
        "open",
        "or",
        "private",
        "rec",
        "sig",
        "struct",
        "then",
        "to",
        "true",
        "try",
        "type",
        "val",
        "virtual",
        "when",
        "while",
        "with",
    ],
    types: &[
        "array", "bool", "bytes", "char", "exn", "float", "int", "int32", "int64", "list",
        "option", "ref", "result", "string", "unit",
    ],
    block: &[("(*", "*)")],
    quotes: &[quote("\"", "\"", BACKSLASH, true)],
    characters: true,
    capitals: Some(Token::Type),
    ..PLAIN
};

static POWERSHELL: Rules = Rules {
    keywords: &[
        "begin",
        "break",
        "catch",
        "class",
        "continue",
        "data",
        "do",
        "dynamicparam",
        "else",
        "elseif",
        "end",
        "enum",
        "exit",
        "filter",
        "finally",
        "for",
        "foreach",
        "function",
        "if",
        "in",
        "param",
        "process",
        "return",
        "switch",
        "throw",
        "trap",
        "try",
        "until",
        "using",
        "while",
    ],
    types: &["bool", "hashtable", "int", "string", "switch", "void"],
    any_case: true,
    comment: &["#"],
    block: &[("<#", "#>")],
    quotes: &[
        quote("@\"", "\"@", None, true),
        quote("@'", "'@", None, true),
        quote("\"", "\"", Some(b'`'), true),
        quote("'", "'", None, true),
    ],
    capitals: Some(Token::Type),
    marks: b"$",
    dashes: true,
    ..PLAIN
};

static PROLOG: Rules = Rules {
    keywords: &[
        "assert",
        "asserta",
        "assertz",
        "discontiguous",
        "dynamic",
        "fail",
        "false",
        "findall",
        "halt",
        "initialization",
        "is",
        "mod",
        "module",
        "not",
        "retract",
        "true",
        "use_module",
    ],
    comment: &["%"],
    block: SLASHES,
    capitals: Some(Token::Type),
    ..PLAIN
};

static POSTSCRIPT: Rules = Rules {
    keywords: &[
        "add",
        "aload",
        "arc",
        "arcn",
        "array",
        "astore",
        "begin",
        "bind",
        "clip",
        "closepath",
        "concat",
        "copy",
        "currentdict",
        "currentpoint",
        "curveto",
        "cvs",
        "def",
        "dict",
        "div",
        "dup",
        "end",
        "eq",
        "exch",
        "exec",
        "exit",
        "false",
        "fill",
        "findfont",
        "for",
        "forall",
        "ge",
        "get",
        "grestore",
        "gsave",
        "gt",
        "idiv",
        "if",
        "ifelse",
        "index",
        "le",
        "length",
        "lineto",
        "load",
        "loop",
        "lt",
        "makefont",
        "mod",
        "moveto",
        "mul",
        "ne",
        "neg",
        "newpath",
        "not",
        "pop",
        "put",
        "repeat",
        "restore",
        "rlineto",
        "rmoveto",
        "roll",
        "rotate",
        "save",
        "scale",
        "scalefont",
        "setcolor",
        "setfont",
        "setgray",
        "setlinewidth",
        "setrgbcolor",
        "show",
        "showpage",
        "stroke",
        "sub",
        "translate",
        "true",
    ],
    comment: &["%"],
    quotes: &[quote("(", ")", BACKSLASH, true)],
    calls: false,
    marks: b"/",
    ..PLAIN
};

static PYTHON: Rules = Rules {
    keywords: &[
        "False", "None", "True", "and", "as", "assert", "async", "await", "break", "case", "class",
        "continue", "def", "del", "elif", "else", "except", "finally", "for", "from", "global",
        "if", "import", "in", "is", "lambda", "match", "nonlocal", "not", "or", "pass", "raise",
        "return", "try", "while", "with", "yield",
    ],
    types: &[
        "bool",
        "bytes",
        "cls",
        "dict",
        "float",
        "frozenset",
        "int",
        "list",
        "object",
        "self",
        "set",
        "str",
        "tuple",
        "type",
    ],
    comment: &["#"],
    quotes: &[
        quote("\"\"\"", "\"\"\"", BACKSLASH, true),
        quote("'''", "'''", BACKSLASH, true),
        DOUBLE,
        SINGLE,
    ],
    capitals: Some(Token::Type),
    marks: b"@",
    ..PLAIN
};

static RUST: Rules = Rules {
    keywords: &[
        "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum",
        "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move",
        "mut", "pub", "ref", "return", "self", "static", "struct", "super", "trait", "true",
        "type", "union", "unsafe", "use", "where", "while",
    ],
    types: &[
        "bool", "char", "f32", "f64", "i128", "i16", "i32", "i64", "i8", "isize", "str", "u128",
        "u16", "u32", "u64", "u8", "usize",
    ],
    comment: &["//"],
    block: SLASHES,
    quotes: &[
        quote("r##\"", "\"##", None, true),
        quote("r#\"", "\"#", None, true),
        quote("r\"", "\"", None, true),
        quote("b\"", "\"", BACKSLASH, true),
        quote("\"", "\"", BACKSLASH, true),
    ],
    characters: true,
    capitals: Some(Token::Type),
    ..PLAIN
};

static SQL: Rules = Rules {
    keywords: &[
        "add",
        "all",
        "alter",
        "and",
        "as",
        "asc",
        "begin",
        "between",
        "by",
        "case",
        "check",
        "column",
        "commit",
        "constraint",
        "create",
        "cross",
        "default",
        "delete",
        "desc",
        "distinct",
        "drop",
        "else",
        "end",
        "except",
        "exists",
        "false",
        "foreign",
        "from",
        "full",
        "group",
        "having",
        "if",
        "in",
        "index",
        "inner",
        "insert",
        "intersect",
        "into",
        "is",
        "join",
        "key",
        "left",
        "like",
        "limit",
        "not",
        "null",
        "offset",
        "on",
        "or",
        "order",
        "outer",
        "over",
        "partition",
        "primary",
        "references",
        "returning",
        "right",
        "rollback",
        "select",
        "set",
        "table",
        "then",
        "transaction",
        "true",
        "truncate",
        "union",
        "unique",
        "update",
        "using",
        "values",
        "view",
        "when",
        "where",
        "with",
    ],
    types: &[
        "bigint",
        "blob",
        "boolean",
        "char",
        "date",
        "decimal",
        "double",
        "float",
        "int",
        "integer",
        "json",
        "jsonb",
        "numeric",
        "real",
        "serial",
        "smallint",
        "text",
        "time",
        "timestamp",
        "timestamptz",
        "uuid",
        "varchar",
    ],
    any_case: true,
    comment: &["--"],
    block: SLASHES,
    quotes: &[quote("'", "'", None, true), quote("\"", "\"", None, false)],
    ..PLAIN
};

static XL: Rules = Rules {
    keywords: &[
        "as", "by", "constant", "data", "do", "else", "false", "for", "if", "import", "in", "is",
        "loop", "mod", "nil", "not", "or", "and", "rem", "then", "true", "until", "when", "where",
        "while", "with", "xor",
    ],
    types: &[
        "block", "boolean", "infix", "integer", "name", "postfix", "prefix", "real", "symbol",
        "text", "tree",
    ],
    comment: &["//"],
    block: SLASHES,
    quotes: &[quote("<<", ">>", None, true), DOUBLE, SINGLE],
    ..PLAIN
};

// ---- The scanner ----------------------------------------------------------------

struct Scan<'a> {
    text: &'a str,
    /// Always on a character's boundary.
    at: usize,
    out: Vec<(Range<usize>, Token)>,
}

fn starts_word(c: char) -> bool {
    c == '_' || c.is_alphabetic()
}

fn in_word(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}

impl Scan<'_> {
    fn rest(&self) -> &str {
        &self.text[self.at..]
    }

    fn byte(&self, at: usize) -> Option<u8> {
        self.text.as_bytes().get(at).copied()
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    /// Moves past one character.
    fn skip(&mut self) {
        self.at += self.peek().map_or(0, char::len_utf8);
    }

    /// Moves past the spaces and tabs here.
    fn blanks(&mut self) {
        while matches!(self.byte(self.at), Some(b' ' | b'\t')) {
            self.at += 1;
        }
    }

    /// Moves past what `keep` takes.
    fn run(&mut self, keep: impl Fn(char) -> bool) {
        let rest = self.rest();
        self.at += rest.find(|c| !keep(c)).unwrap_or(rest.len());
    }

    /// Where this line ends, before its line break.
    fn line_end(&self) -> usize {
        self.rest()
            .find('\n')
            .map_or(self.text.len(), |i| self.at + i)
    }

    /// `range` is a `token`; joined to the one before when it goes on.
    fn put(&mut self, range: Range<usize>, token: Token) {
        if range.is_empty() {
            return;
        }
        match self.out.last_mut() {
            Some((last, t)) if *t == token && last.end == range.start => last.end = range.end,
            _ => self.out.push((range, token)),
        }
    }

    /// From here up to `end` is a `token`; goes on after it.
    fn take(&mut self, end: usize, token: Token) {
        self.put(self.at..end, token);
        self.at = end;
    }

    /// Up to and with `close`, or to the end of the text.
    fn take_to(&mut self, open: usize, close: &str, token: Token) {
        let from = self.at + open;
        let end = self.text[from..]
            .find(close)
            .map_or(self.text.len(), |i| from + i + close.len());
        self.take(end, token);
    }

    /// Where a string opened here ends: after its closing mark, or where
    /// its line or the text does.
    fn string_end(&self, q: &Quote) -> usize {
        let bytes = self.text.as_bytes();
        let mut at = self.at + q.open.len();
        while at < bytes.len() {
            if q.escape == Some(bytes[at]) {
                at += 1;
                at += self.text[at..].chars().next().map_or(0, char::len_utf8);
            } else if !q.lines && bytes[at] == b'\n' {
                return at;
            } else if bytes[at..].starts_with(q.close.as_bytes()) {
                return at + q.close.len();
            } else {
                at += 1;
            }
        }
        bytes.len()
    }

    /// A string in one of `quotes`, if one opens here.
    fn string(&mut self, quotes: &[Quote], token: Token) -> bool {
        let Some(q) = quotes.iter().find(|q| self.rest().starts_with(q.open)) else {
            return false;
        };
        self.take(self.string_end(q), token);
        true
    }

    /// A number, if a digit is here: with its letters (`0xff`, `10px`,
    /// `1e-3`) and its fraction, but not the dots of `0..9`.
    fn number(&mut self) -> bool {
        if !self.byte(self.at).is_some_and(|b| b.is_ascii_digit()) {
            return false;
        }
        let hex = self.byte(self.at + 1).is_some_and(|b| b | 0x20 == b'x');
        let mut at = self.at + 1;
        while let Some(b) = self.byte(at) {
            let next = self.byte(at + 1).is_some_and(|b| b.is_ascii_digit());
            let exponent = !hex && matches!(self.byte(at - 1), Some(b'e' | b'E'));
            let part = b.is_ascii_alphanumeric()
                || b == b'_'
                || (b == b'.' && next)
                || (matches!(b, b'+' | b'-') && next && exponent);
            if !part {
                break;
            }
            at += 1;
        }
        self.take(at, Token::Number);
        true
    }

    /// Reads all of the text by one language's `rules`.
    fn words(&mut self, rules: &Rules) {
        // Only spaces so far in this line.
        let mut fresh = true;
        while let Some(c) = self.peek() {
            let start = self.at;
            if c.is_whitespace() {
                fresh |= c == '\n';
                self.skip();
                continue;
            }
            let first = std::mem::replace(&mut fresh, false);
            let apart = !rules.apart || self.text[..start].ends_with(char::is_whitespace);
            if let Some(&(open, close)) =
                (rules.block.iter()).find(|(open, _)| self.rest().starts_with(open))
            {
                self.take_to(open.len(), close, Token::Comment);
                continue;
            }
            if (apart || start == 0) && rules.comment.iter().any(|m| self.rest().starts_with(m)) {
                self.take(self.line_end(), Token::Comment);
                continue;
            }
            if first && rules.directives && c == '#' {
                self.directive();
                continue;
            }
            if self.string(rules.quotes, Token::String)
                || (rules.characters && self.character())
                || self.number()
            {
                continue;
            }
            if c.is_ascii() && rules.marks.contains(&(c as u8)) {
                self.marked();
                continue;
            }
            if !starts_word(c) {
                self.skip();
                continue;
            }
            self.run(|c| in_word(c) || (rules.dashes && c == '-'));
            let word = &self.text[start..self.at];
            let known = |list: &[&str]| {
                list.iter().any(|w| {
                    if rules.any_case {
                        w.eq_ignore_ascii_case(word)
                    } else {
                        *w == word
                    }
                })
            };
            let next = self.byte(self.at);
            let called = next == Some(b'(')
                // A Rust macro: `println!(`.
                || (next == Some(b'!')
                    && matches!(self.byte(self.at + 1), Some(b'(' | b'[' | b'{')));
            let token = if known(rules.keywords) {
                Some(Token::Keyword)
            } else if known(rules.types) {
                Some(Token::Type)
            } else if rules.calls && called {
                Some(Token::Name)
            } else if c.is_uppercase() {
                rules.capitals
            } else {
                None
            };
            if let Some(token) = token {
                self.put(start..self.at, token);
            }
        }
    }

    /// `#include <file>`, `#define`, `#region`.
    fn directive(&mut self) {
        let start = self.at;
        self.at += 1;
        self.blanks();
        let word = self.at;
        self.run(in_word);
        let include = &self.text[word..self.at] == "include";
        self.put(start..self.at, Token::Keyword);
        self.blanks();
        if include && self.byte(self.at) == Some(b'<') {
            let q = quote("<", ">", None, false);
            self.take(self.string_end(&q), Token::String);
        }
    }

    /// `$name`, `${name}`, `$1`, `@name`, `/name`.
    fn marked(&mut self) {
        let start = self.at;
        self.at += 1;
        let braced = self.byte(self.at) == Some(b'{') && self.byte(start) == Some(b'$');
        if braced {
            self.at += 1;
        }
        let word = self.at;
        self.run(in_word);
        if word == self.at {
            return;
        }
        if braced && self.byte(self.at) == Some(b'}') {
            self.at += 1;
        }
        self.put(start..self.at, Token::Name);
    }

    /// `'x'` or `'\n'`; a mark alone (`'a`) is a lifetime or a type
    /// variable.
    fn character(&mut self) -> bool {
        if self.byte(self.at) != Some(b'\'') {
            return false;
        }
        let inside = &self.text[self.at + 1..];
        let mut chars = inside.char_indices();
        let end = match chars.next() {
            Some((_, '\\')) => {
                // The longest is `'\u{10ffff}'`.
                chars.next();
                chars.take(10).find(|(_, c)| *c == '\'').map(|(i, _)| i)
            }
            Some((_, '\'' | '\n')) | None => None,
            Some(_) => chars.next().filter(|(_, c)| *c == '\'').map(|(i, _)| i),
        };
        if let Some(end) = end {
            self.take(self.at + end + 2, Token::String);
            return true;
        }
        let start = self.at;
        self.at += 1;
        self.run(in_word);
        self.put(start..self.at, Token::Type);
        true
    }

    /// The value after a key in a settings file, up to `end`: strings,
    /// numbers and yes-or-no words, then a comment after a space.
    fn value(&mut self, end: usize, comments: &[u8]) {
        const WORDS: [&str; 8] = ["true", "false", "null", "yes", "no", "on", "off", "~"];
        while self.at < end {
            let Some(c) = self.peek() else { return };
            let start = self.at;
            let apart = self.text[..start].ends_with([' ', '\t']);
            if apart && c.is_ascii() && comments.contains(&(c as u8)) {
                self.take(end, Token::Comment);
            } else if self.string(&[DOUBLE, SINGLE], Token::String) {
                // An escaped line break may have taken it into the next line.
            } else if !(c.is_ascii_digit() || c == '~' || starts_word(c)) {
                self.skip();
            } else {
                self.run(|c| !c.is_whitespace() && !matches!(c, ',' | ']' | '}' | '"' | '\''));
                let word = &self.text[start..self.at];
                let token = if WORDS.iter().any(|w| w.eq_ignore_ascii_case(word)) {
                    Token::Keyword
                } else if c.is_ascii_digit()
                    && (word.bytes()).all(|b| b.is_ascii_alphanumeric() || b"_.:+-".contains(&b))
                {
                    Token::Number
                } else {
                    continue;
                };
                self.put(start..self.at, token);
            }
        }
    }
}

// ---- Languages with a scanner of their own --------------------------------------

/// Calls `read` at the start of each line with where the line ends, then
/// goes on to the next.
fn by_line(scan: &mut Scan, mut read: impl FnMut(&mut Scan, usize)) {
    while scan.at < scan.text.len() {
        let end = scan.line_end();
        read(scan, end);
        // What was read may have run on past this line.
        if scan.at <= end {
            scan.at = (end + 1).min(scan.text.len());
        } else {
            scan.at = (scan.line_end() + 1).min(scan.text.len());
        }
    }
}

/// Whole lines, by their first character.
fn diff(scan: &mut Scan) {
    by_line(scan, |scan, end| {
        let line = &scan.text[scan.at..end];
        let file = |mark: &str| {
            line.strip_prefix(mark)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '\t']))
        };
        let token = if file("+++") || file("---") || file("***") {
            Token::Heading
        } else if line.starts_with("@@") {
            Token::Name
        } else if line.starts_with('+') || line.starts_with('>') {
            Token::Added
        } else if line.starts_with('-') || line.starts_with('<') {
            Token::Removed
        } else if line.starts_with('!') {
            Token::Type
        } else if line.starts_with("diff ") || line.starts_with("index ") || line.starts_with('#') {
            Token::Comment
        } else {
            return;
        };
        scan.take(end, token);
    });
}

/// `key=value` fields between bars. A line without them is all key, which
/// is what people use this one for.
fn fix(scan: &mut Scan) {
    const ENDS: [char; 4] = ['\n', '|', '\u{1}', '\u{2401}'];
    while scan.at < scan.text.len() {
        let start = scan.at;
        scan.run(|c| c != '=' && !ENDS.contains(&c));
        scan.put(start..scan.at, Token::Name);
        if scan.byte(scan.at) == Some(b'=') {
            scan.at += 1;
            let value = scan.at;
            scan.run(|c| !ENDS.contains(&c));
            scan.put(value..scan.at, Token::String);
        }
        scan.skip();
    }
}

fn ini(scan: &mut Scan) {
    by_line(scan, |scan, end| {
        scan.blanks();
        match scan.byte(scan.at) {
            Some(b'#' | b';') => return scan.take(end, Token::Comment),
            Some(b'[') => {
                let title = scan.text[scan.at..end].rfind(']');
                let title = title.map_or(end, |i| scan.at + i + 1);
                scan.take(title, Token::Heading);
            }
            _ => {
                if let Some(equals) = scan.text[scan.at..end].find('=') {
                    let key = scan.text[scan.at..scan.at + equals].trim_end().len();
                    scan.take(scan.at + key, Token::Name);
                }
            }
        }
        scan.value(end, b"#;");
    });
}

fn json(scan: &mut Scan) {
    while let Some(c) = scan.peek() {
        let start = scan.at;
        if scan.rest().starts_with("//") {
            scan.take(scan.line_end(), Token::Comment);
        } else if scan.rest().starts_with("/*") {
            scan.take_to(2, "*/", Token::Comment);
        } else if c == '"' || c == '\'' {
            let q = if c == '"' { &DOUBLE } else { &SINGLE };
            let end = scan.string_end(q);
            // A key is a string with a colon after it.
            let after = scan.text[end..].trim_start_matches([' ', '\t']);
            let key = after.starts_with(':');
            scan.take(end, if key { Token::Name } else { Token::String });
        } else if scan.number() {
        } else if starts_word(c) {
            scan.run(in_word);
            if matches!(&scan.text[start..scan.at], "true" | "false" | "null") {
                scan.put(start..scan.at, Token::Keyword);
            }
        } else {
            scan.skip();
        }
    }
}

fn yaml(scan: &mut Scan) {
    by_line(scan, |scan, end| {
        let line = &scan.text[scan.at..end];
        if matches!(line.trim_end(), "---" | "...") {
            return scan.take(end, Token::Heading);
        }
        scan.blanks();
        while scan.at < end && scan.rest().starts_with("- ") {
            scan.take(scan.at + 1, Token::Keyword);
            scan.blanks();
        }
        if scan.byte(scan.at) == Some(b'#') {
            return scan.take(end, Token::Comment);
        }
        // The key: up to a colon with a space or nothing after it, before
        // any comment.
        let line = &scan.text[scan.at..end];
        let mut key = None;
        let mut before = 0;
        for (i, b) in line.bytes().enumerate() {
            if b == b'#' && matches!(before, b' ' | b'\t') {
                break;
            }
            if b == b':'
                && matches!(
                    line.as_bytes().get(i + 1),
                    None | Some(b' ' | b'\t' | b'\r')
                )
            {
                key = Some(i);
                break;
            }
            before = b;
        }
        // `{ a: b }` and `[a: b]` are values.
        if let Some(key) = key.filter(|_| !line.starts_with(['{', '['])) {
            scan.take(scan.at + key, Token::Name);
            scan.at += 1;
            scan.blanks();
        }
        // An anchor, its use, or a tag.
        if matches!(scan.byte(scan.at), Some(b'&' | b'*' | b'!')) && scan.at < end {
            let start = scan.at;
            scan.run(|c| !c.is_whitespace());
            scan.put(start..scan.at, Token::Type);
        }
        scan.value(end, b"#");
    });
}

fn css(scan: &mut Scan) {
    // For each open brace, whether rules are inside it (`@media {`) rather
    // than properties.
    let mut open: Vec<bool> = Vec::new();
    // The rule being read is one that has rules inside.
    let mut nests = false;
    // At the start of a property, before its colon.
    let mut property = false;
    while let Some(c) = scan.peek() {
        let start = scan.at;
        let selecting = open.last().copied().unwrap_or(true);
        if scan.rest().starts_with("/*") {
            scan.take_to(2, "*/", Token::Comment);
            continue;
        }
        if scan.string(&[DOUBLE, SINGLE], Token::String) || (!selecting && scan.number()) {
            continue;
        }
        match c {
            '{' => {
                open.push(std::mem::take(&mut nests));
                property = true;
                scan.skip();
            }
            '}' => {
                open.pop();
                property = true;
                scan.skip();
            }
            ';' => {
                nests = false;
                property = true;
                scan.skip();
            }
            ':' => {
                property = false;
                scan.skip();
                if selecting {
                    // `:hover`, `::before`.
                    scan.run(|c| c == ':');
                    scan.run(|c| in_word(c) || c == '-');
                    scan.put(start..scan.at, Token::Type);
                }
            }
            '@' | '!' => {
                scan.skip();
                scan.run(|c| in_word(c) || c == '-');
                let word = &scan.text[start..scan.at];
                nests |= ["@media", "@supports", "@layer", "@container", "@scope"].contains(&word)
                    || word.ends_with("keyframes");
                scan.put(start..scan.at, Token::Keyword);
            }
            '#' | '.' if selecting || c == '#' => {
                scan.skip();
                scan.run(|c| in_word(c) || c == '-');
                if scan.at > start + 1 {
                    let token = if selecting {
                        Token::Type
                    } else {
                        Token::Number
                    };
                    scan.put(start..scan.at, token);
                }
            }
            c if starts_word(c) || c == '-' => {
                scan.run(|c| in_word(c) || c == '-');
                let token = if selecting {
                    Token::Keyword
                } else if property {
                    Token::Name
                } else if scan.byte(scan.at) == Some(b'(') {
                    Token::Type
                } else {
                    continue;
                };
                scan.put(start..scan.at, token);
            }
            _ => scan.skip(),
        }
    }
}

fn xml(scan: &mut Scan) {
    while let Some(next) = scan.rest().find(['<', '&']) {
        scan.at += next;
        let start = scan.at;
        if scan.rest().starts_with("<!--") {
            scan.take_to(4, "-->", Token::Comment);
        } else if scan.rest().starts_with("<![CDATA[") {
            scan.take_to(9, "]]>", Token::String);
        } else if scan.rest().starts_with("<?") {
            scan.take_to(2, "?>", Token::Comment);
        } else if scan.rest().starts_with("<!") {
            scan.take_to(2, ">", Token::Comment);
        } else if scan.byte(start) == Some(b'&') {
            // `&amp;`
            scan.skip();
            scan.run(|c| c.is_ascii_alphanumeric() || c == '#');
            if scan.byte(scan.at) == Some(b';') {
                scan.at += 1;
                scan.put(start..scan.at, Token::Number);
            }
        } else {
            scan.skip();
            scan.run(|c| c == '/');
            if !scan.peek().is_some_and(starts_word) {
                continue;
            }
            let named = |c: char| in_word(c) || matches!(c, '-' | ':' | '.');
            scan.run(named);
            scan.put(start..scan.at, Token::Keyword);
            // Its attributes, up to the end of the tag.
            while let Some(c) = scan.peek() {
                let start = scan.at;
                if c == '>' || scan.rest().starts_with("/>") {
                    let end = start + if c == '>' { 1 } else { 2 };
                    scan.take(end, Token::Keyword);
                    break;
                } else if c == '<' {
                    break;
                } else if c == '"' || c == '\'' {
                    let mark = if c == '"' { "\"" } else { "'" };
                    scan.take_to(1, mark, Token::String);
                } else if starts_word(c) {
                    scan.run(named);
                    scan.put(start..scan.at, Token::Name);
                } else {
                    scan.skip();
                }
            }
        }
    }
}

fn tex(scan: &mut Scan) {
    while let Some(c) = scan.peek() {
        let start = scan.at;
        match c {
            '%' => scan.take(scan.line_end(), Token::Comment),
            '\\' => {
                scan.skip();
                scan.run(|c| c.is_ascii_alphabetic() || c == '@');
                if scan.at == start + 1 {
                    // `\%`, `\\`
                    scan.skip();
                } else if scan.byte(scan.at) == Some(b'*') {
                    scan.at += 1;
                }
                let place = matches!(&scan.text[start..scan.at], "\\begin" | "\\end");
                scan.put(start..scan.at, Token::Keyword);
                if place && scan.byte(scan.at) == Some(b'{') {
                    scan.at += 1;
                    let name = scan.at;
                    scan.run(|c| in_word(c) || c == '*');
                    scan.put(name..scan.at, Token::Type);
                }
            }
            '$' => {
                scan.run(|c| c == '$');
                scan.put(start..scan.at, Token::String);
            }
            _ if scan.number() => {}
            _ => scan.skip(),
        }
    }
}

/// Text between two of the same mark in one line, colouring the marks too.
/// None when `mark` doesn't open anything here.
fn paired(line: &str, mark: &str) -> Option<usize> {
    let inside = line.strip_prefix(mark)?;
    if inside.starts_with(char::is_whitespace) || inside.starts_with(mark) {
        return None;
    }
    inside.find(mark).map(|i| mark.len() + i + mark.len())
}

/// The marks inside one line of `md` or `asciidoc`, up to `end`. A mark with
/// no other in its line is looked for only once.
fn inline(scan: &mut Scan, end: usize, marks: &[(&str, Token)]) {
    let mut alone = [false; 8];
    while scan.at < end {
        let line = &scan.text[scan.at..end];
        // `[words](address)`, or `[words]`.
        if line.starts_with('[') {
            let Some(close) = line.find([']', '\n']) else {
                // No other bracket closes in this line either.
                scan.at += 1;
                let rest = scan.text[scan.at..end].trim_start_matches('[');
                scan.at = end - rest.len();
                if rest.contains('[') {
                    scan.at = end;
                }
                continue;
            };
            scan.take(scan.at + close + 1, Token::Name);
            if scan.byte(scan.at) == Some(b'(') {
                let q = quote("(", ")", None, false);
                scan.take(scan.string_end(&q), Token::String);
            }
            continue;
        }
        let mut found = None;
        for (i, (mark, token)) in marks.iter().enumerate() {
            if !line.starts_with(mark) || alone[i.min(7)] {
                continue;
            }
            match paired(line, mark) {
                Some(len) => {
                    found = Some((len, *token));
                    break;
                }
                None => alone[i.min(7)] = !line[mark.len()..].contains(mark),
            }
        }
        match found {
            Some((len, token)) => scan.take(scan.at + len, token),
            None => {
                // The whole run of a mark, so `****` is not read again.
                let c = scan.peek().unwrap_or(' ');
                scan.skip();
                if matches!(c, '*' | '_' | '`') {
                    scan.run(|next| next == c);
                } else if in_word(c) {
                    // `snake_case` has no emphasis in it.
                    scan.run(in_word);
                }
                scan.at = scan.at.min(end);
            }
        }
    }
}

fn markdown(scan: &mut Scan) {
    by_line(scan, |scan, end| {
        scan.blanks();
        let line = &scan.text[scan.at.min(end)..end];
        let title = line.trim_start_matches('#');
        let level = line.len() - title.len();
        if (1..=6).contains(&level) && (title.is_empty() || title.starts_with(' ')) {
            return scan.take(end, Token::Heading);
        }
        if line.starts_with('>') {
            return scan.take(end, Token::Comment);
        }
        list_mark(scan, end);
        inline(
            scan,
            end,
            &[
                ("`", Token::String),
                ("**", Token::Keyword),
                ("__", Token::Keyword),
                ("*", Token::Type),
                ("_", Token::Type),
            ],
        );
    });
}

/// `- `, `* `, `+ ` or `1. ` at the start of a line.
fn list_mark(scan: &mut Scan, end: usize) {
    let line = &scan.text[scan.at.min(end)..end];
    let marks = line.trim_start_matches(|c: char| c.is_ascii_digit());
    let digits = line.len() - marks.len();
    let mark = if digits == 0 {
        line.len() - line.trim_start_matches(['*', '.', '-', '+']).len()
    } else if marks.starts_with('.') {
        digits + 1
    } else {
        0
    };
    if mark > 0 && line[mark..].starts_with(' ') {
        scan.take(scan.at + mark, Token::Keyword);
    }
}

fn asciidoc(scan: &mut Scan) {
    // The line that closes the block being read, and what is in it.
    let mut inside: Option<(String, Token)> = None;
    by_line(scan, |scan, end| {
        let line = scan.text[scan.at..end].trim_end();
        if let Some((close, token)) = &inside {
            let (closes, token) = (line == close, *token);
            scan.take(end, token);
            if closes {
                inside = None;
            }
            return;
        }
        let whole = |c: char| line.len() >= 4 && line.chars().all(|x| x == c);
        if whole('/') {
            inside = Some((line.to_owned(), Token::Comment));
            return scan.take(end, Token::Comment);
        }
        if whole('-') || whole('.') || whole('+') {
            inside = Some((line.to_owned(), Token::String));
            return scan.take(end, Token::String);
        }
        if whole('=') || whole('*') || whole('_') {
            return scan.take(end, Token::Comment);
        }
        if line.starts_with("//") {
            return scan.take(end, Token::Comment);
        }
        let title = line.trim_start_matches('=');
        if title.len() < line.len() && title.starts_with(' ') {
            return scan.take(end, Token::Heading);
        }
        // `.Title`, `[source,rust]`, `:toc: left`.
        if line.starts_with('.') && line[1..].starts_with(|c| c != '.' && c != ' ') {
            return scan.take(end, Token::Heading);
        }
        if line.starts_with('[') && line.ends_with(']') {
            return scan.take(end, Token::Type);
        }
        if let Some(name) = line.strip_prefix(':')
            && let Some(close) = name.find(':').filter(|i| *i > 0)
        {
            scan.take(scan.at + close + 2, Token::Name);
            return;
        }
        // `term:: what it is`
        if let Some(at) = line
            .find(":: ")
            .or_else(|| line.ends_with("::").then(|| line.len().saturating_sub(2)))
        {
            scan.take(scan.at + at + 2, Token::Name);
        } else {
            list_mark(scan, end);
        }
        inline(
            scan,
            end,
            &[
                ("`", Token::String),
                ("*", Token::Keyword),
                ("_", Token::Type),
            ],
        );
    });
}

#[cfg(test)]
mod tests {
    use super::Token::*;
    use super::*;

    /// What is coloured, as its text and what it is.
    fn read<'a>(lang: &str, code: &'a str) -> Vec<(&'a str, Token)> {
        highlight(lang, code)
            .into_iter()
            .map(|(r, t)| (&code[r], t))
            .collect()
    }

    /// Asserts that each of `these` is among what is coloured in `code`.
    #[track_caller]
    fn has(lang: &str, code: &str, these: &[(&str, Token)]) {
        let all = read(lang, code);
        for this in these {
            assert!(all.contains(this), "{lang}: no {this:?} in {all:?}");
        }
    }

    /// One of each language's names, and all the others it goes by.
    const NAMES: &[&[&str]] = &[
        &["asciidoc", "adoc"],
        &["autohotkey", "ahk"],
        &["bash", "sh", "shell", "zsh"],
        &["coffeescript", "coffee"],
        &["cpp", "c", "c++", "h", "h++", "hpp", "cc", "cxx", "hxx"],
        &["cs", "csharp", "c#"],
        &["css"],
        &["diff", "patch"],
        &["fix"],
        &["glsl"],
        &["go", "golang"],
        &["ini", "toml"],
        &["java"],
        &["js", "javascript", "jsx", "ts", "typescript", "tsx"],
        &["json", "jsonc", "json5"],
        &["md", "markdown", "mkd"],
        &["ml", "ocaml"],
        &["powershell", "ps1", "pwsh"],
        &["prolog"],
        &["ps", "postscript"],
        &["py", "python"],
        &["rs", "rust"],
        &["sql"],
        &["tex", "latex"],
        &["xl"],
        &["xml", "html", "xhtml", "svg", "rss", "plist"],
        &["yaml", "yml"],
    ];

    #[test]
    fn every_name_is_known_in_any_case() {
        for name in NAMES.iter().copied().flatten() {
            assert!(language(name).is_some(), "{name}");
            assert!(language(&name.to_uppercase()).is_some(), "{name}");
        }
    }

    #[test]
    fn an_unknown_language_is_plain() {
        assert!(highlight("", "let x = 1;").is_empty());
        assert!(highlight("klingon", "let x = \"1\"; // no").is_empty());
        assert!(highlight("rust", "").is_empty());
    }

    #[test]
    fn rust() {
        let code = "fn main() {\n    println!(\"gg {}\", 'x'); // hi\n}";
        assert_eq!(
            read("rust", code),
            [
                ("fn", Keyword),
                ("main", Name),
                ("println", Name),
                ("\"gg {}\"", String),
                ("'x'", String),
                ("// hi", Comment),
            ]
        );
        has(
            "rs",
            "impl<'a> Foo<'a> { let c = '\\u{1f525}'; for i in 0..10u8 {} let r = r#\"a\"b\"#; }",
            &[
                ("'a", Type),
                ("Foo", Type),
                ("'\\u{1f525}'", String),
                ("0", Number),
                ("10u8", Number),
                ("r#\"a\"b\"#", String),
            ],
        );
    }

    #[test]
    fn c_family() {
        has(
            "cpp",
            "#include <vector>\nint main() { return 0x1F; } /* a\nb */",
            &[
                ("#include", Keyword),
                ("<vector>", String),
                ("int", Type),
                ("main", Name),
                ("return", Keyword),
                ("0x1F", Number),
                ("/* a\nb */", Comment),
            ],
        );
        has(
            "c#",
            "public string Path => @\"C:\\\"; // x\nvar s = $\"{a}\";",
            &[
                ("public", Keyword),
                ("string", Type),
                ("Path", Type),
                ("@\"C:\\\"", String),
                ("// x", Comment),
                ("$\"{a}\"", String),
            ],
        );
        has(
            "glsl",
            "#version 330\nuniform vec3 c; void main() { x = 1.5e-3; }",
            &[
                ("#version", Keyword),
                ("330", Number),
                ("uniform", Keyword),
                ("vec3", Type),
                ("1.5e-3", Number),
            ],
        );
        has(
            "java",
            "@Override public int size() { return this.n; }",
            &[("@Override", Name), ("public", Keyword), ("size", Name)],
        );
        has(
            "ts",
            "const a: string = `x\n${b}`; // y",
            &[
                ("const", Keyword),
                ("string", Type),
                ("`x\n${b}`", String),
                ("// y", Comment),
            ],
        );
        has(
            "go",
            "func add(a int) error { return nil }",
            &[("func", Keyword), ("add", Name), ("error", Type)],
        );
    }

    #[test]
    fn scripts() {
        has(
            "bash",
            "# go\nfor f in *.txt; do echo \"$f\" ${HOME} $# a#b; done",
            &[
                ("# go", Comment),
                ("for", Keyword),
                ("echo", Type),
                ("\"$f\"", String),
                ("${HOME}", Name),
                ("done", Keyword),
            ],
        );
        has(
            "py",
            "@cache\ndef f(self, n: int):\n    \"\"\"Doc\n    more\"\"\"\n    return None  # end",
            &[
                ("@cache", Name),
                ("def", Keyword),
                ("f", Name),
                ("int", Type),
                ("\"\"\"Doc\n    more\"\"\"", String),
                ("None", Keyword),
                ("# end", Comment),
            ],
        );
        has(
            "coffee",
            "square = (x) -> x * 2 unless no\n### long\none ###\n# short",
            &[
                ("2", Number),
                ("unless", Keyword),
                ("### long\none ###", Comment),
                ("# short", Comment),
            ],
        );
        has(
            "ahk",
            "^j::\nMSGBOX, \"hi\" ; say\nReturn",
            &[
                ("MSGBOX", Type),
                ("\"hi\"", String),
                ("; say", Comment),
                ("Return", Keyword),
            ],
        );
        has(
            "ps1",
            "<# a #> ForEach ($x in Get-Item 'a') { }",
            &[
                ("<# a #>", Comment),
                ("ForEach", Keyword),
                ("$x", Name),
                ("Get-Item", Type),
                ("'a'", String),
            ],
        );
        has(
            "sql",
            "select COUNT(*) from t where a = 'it''s' -- why",
            &[
                ("select", Keyword),
                ("COUNT", Name),
                ("'it''s'", String),
                ("-- why", Comment),
            ],
        );
    }

    #[test]
    fn other_word_languages() {
        has(
            "ml",
            "let rec f (x : 'a) = match x with Some y -> 'c' (* no *)",
            &[
                ("let", Keyword),
                ("'a", Type),
                ("Some", Type),
                ("'c'", String),
                ("(* no *)", Comment),
            ],
        );
        has(
            "prolog",
            "likes(mary, X) :- food(X). % all",
            &[("likes", Name), ("X", Type), ("% all", Comment)],
        );
        has(
            "ps",
            "/Times findfont 12 scalefont setfont (hi) show % x",
            &[
                ("/Times", Name),
                ("findfont", Keyword),
                ("12", Number),
                ("(hi)", String),
                ("% x", Comment),
            ],
        );
        has(
            "xl",
            "import IO\nif x then writeln \"a\" // b",
            &[("import", Keyword), ("\"a\"", String), ("// b", Comment)],
        );
    }

    #[test]
    fn diffs_colour_whole_lines() {
        assert_eq!(
            read(
                "diff",
                "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old\n+new\n same\n--flag"
            ),
            [
                ("--- a/x", Heading),
                ("+++ b/x", Heading),
                ("@@ -1 +1 @@", Name),
                ("-old", Removed),
                ("+new", Added),
                ("--flag", Removed),
            ]
        );
    }

    #[test]
    fn settings_files() {
        assert_eq!(
            read(
                "ini",
                "; note\n[server]\nport = 9987 ; the usual\nname = \"gg\"\non = true"
            ),
            [
                ("; note", Comment),
                ("[server]", Heading),
                ("port", Name),
                ("9987", Number),
                ("; the usual", Comment),
                ("name", Name),
                ("\"gg\"", String),
                ("on", Name),
                ("true", Keyword),
            ]
        );
        assert_eq!(
            read("json", "{\"a\" : \"b\", \"n\": -1.5, \"t\": [true, null]}"),
            [
                ("\"a\"", Name),
                ("\"b\"", String),
                ("\"n\"", Name),
                ("1.5", Number),
                ("\"t\"", Name),
                ("true", Keyword),
                ("null", Keyword),
            ]
        );
        assert_eq!(
            read(
                "yaml",
                "---\n# top\nname: \"gg\" # x\nlist:\n  - port: 80\n  - *ref\nurl: http://a:b"
            ),
            [
                ("---", Heading),
                ("# top", Comment),
                ("name", Name),
                ("\"gg\"", String),
                ("# x", Comment),
                ("list", Name),
                ("-", Keyword),
                ("port", Name),
                ("80", Number),
                ("-", Keyword),
                ("*ref", Type),
                ("url", Name),
            ]
        );
        assert_eq!(
            read("fix", "8=FIX.4.2|35=D\nall yellow"),
            [
                ("8", Name),
                ("FIX.4.2", String),
                ("35", Name),
                ("D", String),
                ("all yellow", Name),
            ]
        );
    }

    #[test]
    fn style_sheets() {
        assert_eq!(
            read(
                "css",
                "@media print { a.b:hover { color: #fff; width: calc(1px) } }\n#id { top: 0 }"
            ),
            [
                ("@media", Keyword),
                ("print", Keyword),
                ("a", Keyword),
                (".b:hover", Type),
                ("color", Name),
                ("#fff", Number),
                ("width", Name),
                ("calc", Type),
                ("1px", Number),
                ("#id", Type),
                ("top", Name),
                ("0", Number),
            ]
        );
    }

    #[test]
    fn marked_up_text() {
        assert_eq!(
            read(
                "html",
                "<!-- c --><a href=\"x\" hidden>1 &lt; 2</a><br/> a < b"
            ),
            [
                ("<!-- c -->", Comment),
                ("<a", Keyword),
                ("href", Name),
                ("\"x\"", String),
                ("hidden", Name),
                (">", Keyword),
                ("&lt;", Number),
                ("</a><br/>", Keyword),
            ]
        );
        assert_eq!(
            read(
                "md",
                "# Title\n> said\n- **b** and *i* `c` [w](u) snake_case_name 2 * 3"
            ),
            [
                ("# Title", Heading),
                ("> said", Comment),
                ("-", Keyword),
                ("**b**", Keyword),
                ("*i*", Type),
                ("`c`", String),
                ("[w]", Name),
                ("(u)", String),
            ]
        );
        assert_eq!(
            read(
                "adoc",
                "= Title\n:toc: left\n// c\n* *b* `x`\n----\n= code\n----\nterm:: it"
            ),
            [
                ("= Title", Heading),
                (":toc:", Name),
                ("// c", Comment),
                ("*", Keyword),
                ("*b*", Keyword),
                ("`x`", String),
                ("----", String),
                ("= code", String),
                ("----", String),
                ("term::", Name),
            ]
        );
        assert_eq!(
            read(
                "tex",
                "\\begin{align*} $x$ 100\\% \\section*{A} % c\n\\end{align*}"
            ),
            [
                ("\\begin", Keyword),
                ("align*", Type),
                ("$", String),
                ("$", String),
                ("100", Number),
                ("\\%", Keyword),
                ("\\section*", Keyword),
                ("% c", Comment),
                ("\\end", Keyword),
                ("align*", Type),
            ]
        );
    }

    /// In order, apart, not empty and on characters' boundaries.
    #[track_caller]
    fn check(lang: &str, code: &str) {
        let mut at = 0;
        for (range, _) in highlight(lang, code) {
            assert!(
                at <= range.start && range.start < range.end,
                "{lang} {code:?}: {range:?} after {at}"
            );
            assert!(
                code.get(range.clone()).is_some(),
                "{lang} {code:?}: {range:?}"
            );
            at = range.end;
        }
    }

    #[test]
    fn any_text_is_read_in_linear_time() {
        let started = std::time::Instant::now();
        let long = |part: &str| part.repeat(20_000 / part.len());
        let texts = [
            "a", "(", "[", "[a", "{", "<", "<a ", "<a b=", "\"", "'", "`", "*", "**a", "*a ",
            "_a ", "#", "#[", "/", "/*", "(*", "\\", "$", "${", "@", "&", "&a", "%", "-", "- ",
            "=", "1.", "1e+", ":", "a:", ": ", "\" ", "a\n", "\n", " ", "é", "'\\", "\"\"\"",
            "<!--", "<<", "|", "- - ", "@media{", "a_", "`a ", "[a](",
        ];
        for names in NAMES {
            for text in texts {
                let code = long(text);
                assert!(highlight(names[0], &code).len() <= code.len());
            }
        }
        // Over a thousand texts of 20 kB, a few seconds in a debug build;
        // each one read in quadratic time adds about as much again.
        assert!(
            started.elapsed() < std::time::Duration::from_secs(60),
            "took {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn random_code_never_panics() {
        let parts: Vec<&str> = [
            "\"", "'", "`", "\\", "/", "*", "/*", "*/", "//", "#", "<", ">", "<!--", "-->", "</",
            "&", ";", ":", ": ", "=", "= ", "{", "}", "[", "]", "(", ")", "(*", "$", "@", "%", "!",
            "-", "- ", "+", "|", ".", "..", "0", "1e", "x", "if", "é", "日", "🔥", "\u{2401}", "_",
            "\t", " ", "\n", "\r\n", "\u{2028}", "\"\"\"", "----", "@@", "r#\"", "\\begin{",
        ]
        .into();
        let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
        for _ in 0..3000 {
            let len = (seed % 40) as usize;
            let mut code = std::string::String::new();
            for _ in 0..len {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                code.push_str(parts[(seed % parts.len() as u64) as usize]);
            }
            for names in NAMES {
                check(names[0], &code);
            }
        }
    }
}
