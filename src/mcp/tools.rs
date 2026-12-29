//! The tools of the MCP mode, which are the tools of the agent surface and one tool for each request of the language
//! server and for its diagnostics, and the LSP parameters that the latter build from their arguments.

use serde_json::{Value, json};

use super::arguments::{Arguments, ENCODING, Kind, Param, input_schema};
use crate::semantic;

/// The LSP parameters that a tool builds from its arguments.
#[derive(Clone, Copy)]
enum Shape {
    /// `{"textDocument", "position"}`.
    Position,
    /// `{"textDocument"}`.
    Document,
    References,
    WorkspaceSymbols,
    CodeActions,
    Format,
    FormatRange,
    FormatOnType,
    Rename,
    SelectionRange,
    /// `{"item"}` of the call hierarchy requests.
    Item,
    /// `{"textDocument", "range"}`.
    DocumentRange,
    SemanticTokensDelta,
    /// The diagnostics tool, which sends no request.
    Diagnostics,
    /// A tool of the agent surface, with 1-based positions in its arguments and results.
    Agent(AgentTool),
}

/// The tools of the agent surface.
#[derive(Clone, Copy)]
pub enum AgentTool {
    Validate,
    Diagnose,
    FindSymbol,
    References,
    RenameEdits,
    Outline,
    ExplainAt,
    CheckSpec,
    SpecLookup,
    Scaffold,
    MacroLookup,
}

/// A tool of the MCP mode.
pub struct Tool {
    pub name: &'static str,
    title: &'static str,
    /// The LSP request method, or nothing for the diagnostics tool.
    pub method: Option<&'static str>,
    summary: &'static str,
    /// The parameters of the tool in groups, without the encoding parameter.
    groups: &'static [&'static [Param]],
    shape: Shape,
}

/// The largest tab size that the formatting tools accept. The formatter repeats the indentation unit for every
/// level, so a larger size could exhaust the memory.
const MAXIMUM_TAB_SIZE: u64 = 64;

const FILE: Param = Param {
    name: "file",
    kind: Kind::File,
    description: "The document, as an absolute path, a path relative to the first workspace root, or a file: URI.",
};
const LINE: Param = Param {
    name: "line",
    kind: Kind::Integer { minimum: 0, maximum: None, default: None },
    description: "The 0-based line.",
};
const CHARACTER: Param = Param {
    name: "character",
    kind: Kind::Integer { minimum: 0, maximum: None, default: None },
    description: "The 0-based character offset in the code units of the encoding.",
};
const START_LINE: Param = Param {
    name: "start_line",
    kind: Kind::Integer { minimum: 0, maximum: None, default: None },
    description: "The 0-based line of the start of the range.",
};
const START_CHARACTER: Param = Param {
    name: "start_character",
    kind: Kind::Integer { minimum: 0, maximum: None, default: None },
    description: "The 0-based character offset of the start of the range.",
};
const END_LINE: Param = Param {
    name: "end_line",
    kind: Kind::Integer { minimum: 0, maximum: None, default: None },
    description: "The 0-based line of the end of the range.",
};
const END_CHARACTER: Param = Param {
    name: "end_character",
    kind: Kind::Integer { minimum: 0, maximum: None, default: None },
    description: "The 0-based character offset of the end of the range, which is not included.",
};
const TAB_SIZE: Param = Param {
    name: "tab_size",
    kind: Kind::Integer { minimum: 1, maximum: Some(MAXIMUM_TAB_SIZE), default: Some(4) },
    description: "The number of spaces of one indentation level.",
};
const INSERT_SPACES: Param = Param {
    name: "insert_spaces",
    kind: Kind::Boolean { default: Some(true) },
    description: "Indents with spaces when true and with tabs when false.",
};
const INCLUDE_DECLARATION: Param = Param {
    name: "include_declaration",
    kind: Kind::Boolean { default: Some(true) },
    description: "Includes the definition of the symbol in the result.",
};
const QUERY: Param = Param {
    name: "query",
    kind: Kind::Text { default: Some("") },
    description: "The text that the symbol names contain, compared without letter case. An empty query matches every symbol.",
};
const DIAGNOSTICS: Param = Param {
    name: "diagnostics",
    kind: Kind::Objects,
    description: "The diagnostics of the range, taken unchanged from the result of sas_diagnostics for the same file and encoding.",
};
const CH: Param =
    Param { name: "ch", kind: Kind::Text { default: Some(";") }, description: "The character that was typed." };
const NEW_NAME: Param =
    Param { name: "new_name", kind: Kind::Text { default: None }, description: "The new name of the symbol." };
const ITEM: Param = Param {
    name: "item",
    kind: Kind::Object,
    description: "A call hierarchy item from the result of sas_prepare_call_hierarchy, or the from or to object of an earlier incoming or outgoing call, unchanged and with the same encoding.",
};
const PREVIOUS_RESULT_ID: Param = Param {
    name: "previous_result_id",
    kind: Kind::Text { default: None },
    description: "The resultId of the last semantic tokens result for the same file and encoding.",
};

const DOCUMENT: &[Param] = &[FILE];
const POSITION: &[Param] = &[FILE, LINE, CHARACTER];
const RANGE: &[Param] = &[START_LINE, START_CHARACTER, END_LINE, END_CHARACTER];
const FORMAT: &[Param] = &[TAB_SIZE, INSERT_SPACES];

/// Returns a tool.
const fn tool(
    name: &'static str,
    title: &'static str,
    method: Option<&'static str>,
    summary: &'static str,
    groups: &'static [&'static [Param]],
    shape: Shape,
) -> Tool {
    Tool { name, title, method, summary, groups, shape }
}

const OPTIONAL_FILE: Param = Param {
    name: "file",
    kind: Kind::Optional(&Kind::File),
    description: "A SAS file, as an absolute path or a path relative to the first workspace root.",
};
const AT_FILE: Param =
    Param { name: "file", kind: Kind::File, description: "A SAS file, absolute or relative to the first root." };
const SPEC_DIR: Param = Param {
    name: "spec_dir",
    kind: Kind::File,
    description: "The specdata folder of the dataset, absolute or relative to the first root.",
};
const ONE_BASED: Kind = Kind::Integer { minimum: 1, maximum: None, default: None };
const AT_LINE_NUMBER: Param = Param { name: "line", kind: ONE_BASED, description: "The 1-based line." };
const COLUMN: Param = Param { name: "column", kind: ONE_BASED, description: "The 1-based column." };
const OPTIONAL_LINE: Param = Param { name: "line", kind: Kind::Optional(&ONE_BASED), description: "The 1-based line." };
const OPTIONAL_COLUMN: Param =
    Param { name: "column", kind: Kind::Optional(&ONE_BASED), description: "The 1-based column." };
const CODE: Param = Param {
    name: "code",
    kind: Kind::Optional(&Kind::Text { default: None }),
    description: "SAS code to check instead of a file.",
};
const CONTEXT_FILE: Param = Param {
    name: "context_file",
    kind: Kind::Optional(&Kind::File),
    description: "The file that `code` goes into, which supplies its surroundings.",
};
const AT_LINE: Param = Param {
    name: "at_line",
    kind: Kind::Optional(&ONE_BASED),
    description: "The 1-based line of `context_file` before which `code` goes. Without it `code` goes at the end.",
};
const INCLUDE_INFO: Param = Param {
    name: "include_info",
    kind: Kind::Boolean { default: Some(false) },
    description: "Also report information and hints.",
};
const OPTIONAL_QUERY: Param = Param {
    name: "query",
    kind: Kind::Optional(&Kind::Text { default: None }),
    description: "A part of the name of the symbol.",
};

const DATASET: Param = Param {
    name: "dataset",
    kind: Kind::Optional(&Kind::Text { default: None }),
    description: "The specification dataset that the program writes, when it writes it under another name.",
};
const SPEC_DATASET: Param = Param {
    name: "dataset",
    kind: Kind::Optional(&Kind::Text { default: None }),
    description: "The dataset to describe. Without it the datasets are listed.",
};
const NEEDED_DATASET: Param =
    Param { name: "dataset", kind: Kind::Text { default: None }, description: "The dataset of the specification." };
const VARIABLES: Param = Param {
    name: "variables",
    kind: Kind::Optional(&Kind::Strings),
    description: "Only these variables of the dataset.",
};
const SPEC: Param = Param {
    name: "spec",
    kind: Kind::Optional(&Kind::TextOrStrings),
    description: "Specification workbooks to read instead of the setting specWorkbooks.",
};
const OUTPUT: Param = Param {
    name: "output",
    kind: Kind::Optional(&Kind::Text { default: None }),
    description: "The name of the output data set, by default the dataset name in lower case.",
};
const MACRO_NAME: Param =
    Param { name: "name", kind: Kind::Text { default: None }, description: "The macro name without %." };

const AT: &[Param] = &[AT_FILE, AT_LINE_NUMBER, COLUMN];

/// Returns a tool of the agent surface.
const fn agent(
    name: &'static str,
    title: &'static str,
    summary: &'static str,
    groups: &'static [&'static [Param]],
    tool: AgentTool,
) -> Tool {
    Tool { name, title, method: None, summary, groups, shape: Shape::Agent(tool) }
}

/// The tools that `tools/list` lists.
pub static AGENT_TOOLS: [Tool; 11] = [
    agent(
        "validate_sas",
        "Validate SAS",
        "Check a SAS file, or code before it goes into a file, for errors, risky constructs and differences from the \
         specification. Give `file` or `code`. Call it after each edit of a program.",
        &[&[OPTIONAL_FILE, CODE, CONTEXT_FILE, AT_LINE, INCLUDE_INFO, DATASET]],
        AgentTool::Validate,
    ),
    agent(
        "diagnose",
        "Diagnose workspace",
        "List the errors and warnings of every SAS file of the workspace, or of one file. Call it without `file` before \
         you report the work as done.",
        &[&[OPTIONAL_FILE, DATASET]],
        AgentTool::Diagnose,
    ),
    agent(
        "find_symbol",
        "Find symbol",
        "Find a macro, macro variable, data set or other symbol by name, or the definition of the one at a position.",
        &[&[OPTIONAL_QUERY, OPTIONAL_FILE, OPTIONAL_LINE, OPTIONAL_COLUMN]],
        AgentTool::FindSymbol,
    ),
    agent("references", "References", "Find every use of the symbol at a position.", &[AT], AgentTool::References),
    agent(
        "rename_edits",
        "Rename edits",
        "Return the edits that rename the symbol at a position. No file is changed.",
        &[AT, &[NEW_NAME]],
        AgentTool::RenameEdits,
    ),
    agent("outline", "Outline", "List the steps and macros of a file.", &[&[AT_FILE]], AgentTool::Outline),
    agent("explain_at", "Explain", "Describe the symbol at a position.", &[AT], AgentTool::ExplainAt),
    agent(
        "check_spec",
        "Check against spec",
        "Compare a QC SAS program with the spec data of a specdata folder and list the differences.",
        &[&[AT_FILE, SPEC_DIR]],
        AgentTool::CheckSpec,
    ),
    agent(
        "spec_lookup",
        "Look up specification",
        "Read the study specification instead of the workbooks. Before you write a dataset program, call it once per \
         session without `dataset`, then with the dataset.",
        &[&[SPEC_DATASET, VARIABLES, SPEC]],
        AgentTool::SpecLookup,
    ),
    agent(
        "scaffold_dataset",
        "Scaffold dataset",
        "Return the DATA step of a dataset with the attributes and KEEP list of the specification. Call it after \
         spec_lookup and before you write the program.",
        &[&[NEEDED_DATASET, SPEC, OUTPUT]],
        AgentTool::Scaffold,
    ),
    agent(
        "macro_lookup",
        "Look up macro",
        "Return the parameters of a macro. Call it before the first call of a macro that you write in the session.",
        &[&[MACRO_NAME]],
        AgentTool::MacroLookup,
    ),
];

/// The tools of the language server, which `--legacy-tools` lists.
pub static TOOLS: [Tool; 25] = [
    tool(
        "sas_hover",
        "Hover",
        Some("textDocument/hover"),
        "Describes the symbol at a position.",
        &[POSITION],
        Shape::Position,
    ),
    tool(
        "sas_completion",
        "Completion",
        Some("textDocument/completion"),
        "Lists the completions at a position.",
        &[POSITION],
        Shape::Position,
    ),
    tool(
        "sas_signature_help",
        "Signature help",
        Some("textDocument/signatureHelp"),
        "Shows the signature of the function or macro call at a position.",
        &[POSITION],
        Shape::Position,
    ),
    tool(
        "sas_definition",
        "Definition",
        Some("textDocument/definition"),
        "Finds the definition of the symbol at a position in every file of the workspace.",
        &[POSITION],
        Shape::Position,
    ),
    tool(
        "sas_references",
        "References",
        Some("textDocument/references"),
        "Finds the references to the symbol at a position in every file of the workspace.",
        &[POSITION, &[INCLUDE_DECLARATION]],
        Shape::References,
    ),
    tool(
        "sas_document_highlight",
        "Document highlights",
        Some("textDocument/documentHighlight"),
        "Finds the uses of the symbol at a position in its document.",
        &[POSITION],
        Shape::Position,
    ),
    tool(
        "sas_document_symbols",
        "Document symbols",
        Some("textDocument/documentSymbol"),
        "Lists the symbols of a document as a tree.",
        &[DOCUMENT],
        Shape::Document,
    ),
    tool(
        "sas_document_links",
        "Document links",
        Some("textDocument/documentLink"),
        "Lists the files that a document includes.",
        &[DOCUMENT],
        Shape::Document,
    ),
    tool(
        "sas_workspace_symbols",
        "Workspace symbols",
        Some("workspace/symbol"),
        "Finds the symbols of the workspace whose names contain a query.",
        &[&[QUERY]],
        Shape::WorkspaceSymbols,
    ),
    tool(
        "sas_code_actions",
        "Code actions",
        Some("textDocument/codeAction"),
        "Lists the quick fixes for diagnostics in a range. The result holds edits and changes no file.",
        &[DOCUMENT, RANGE, &[DIAGNOSTICS]],
        Shape::CodeActions,
    ),
    tool(
        "sas_format_document",
        "Format document",
        Some("textDocument/formatting"),
        "Returns the edits that format a document. No file is changed.",
        &[DOCUMENT, FORMAT],
        Shape::Format,
    ),
    tool(
        "sas_format_range",
        "Format range",
        Some("textDocument/rangeFormatting"),
        "Returns the edits that format the lines of a range. No file is changed.",
        &[DOCUMENT, RANGE, FORMAT],
        Shape::FormatRange,
    ),
    tool(
        "sas_format_on_type",
        "Format on type",
        Some("textDocument/onTypeFormatting"),
        "Returns the edits that format the line of a position after a character was typed. No file is changed.",
        &[POSITION, &[CH], FORMAT],
        Shape::FormatOnType,
    ),
    tool(
        "sas_prepare_rename",
        "Prepare rename",
        Some("textDocument/prepareRename"),
        "Returns the range of the symbol at a position that a rename would change.",
        &[POSITION],
        Shape::Position,
    ),
    tool(
        "sas_rename",
        "Rename",
        Some("textDocument/rename"),
        "Returns the edits in every file of the workspace that rename the symbol at a position. No file is changed.",
        &[POSITION, &[NEW_NAME]],
        Shape::Rename,
    ),
    tool(
        "sas_folding_ranges",
        "Folding ranges",
        Some("textDocument/foldingRange"),
        "Lists the folding ranges of a document.",
        &[DOCUMENT],
        Shape::Document,
    ),
    tool(
        "sas_selection_ranges",
        "Selection ranges",
        Some("textDocument/selectionRange"),
        "Returns the nested syntactic ranges around a position.",
        &[POSITION],
        Shape::SelectionRange,
    ),
    tool(
        "sas_prepare_call_hierarchy",
        "Prepare call hierarchy",
        Some("textDocument/prepareCallHierarchy"),
        "Returns the call hierarchy item of the macro at a position.",
        &[POSITION],
        Shape::Position,
    ),
    tool(
        "sas_incoming_calls",
        "Incoming calls",
        Some("callHierarchy/incomingCalls"),
        "Lists the macros and files that call a call hierarchy item.",
        &[&[ITEM]],
        Shape::Item,
    ),
    tool(
        "sas_outgoing_calls",
        "Outgoing calls",
        Some("callHierarchy/outgoingCalls"),
        "Lists the macros that a call hierarchy item calls.",
        &[&[ITEM]],
        Shape::Item,
    ),
    tool(
        "sas_inlay_hints",
        "Inlay hints",
        Some("textDocument/inlayHint"),
        "Lists the parameter name hints of the macro calls in a range.",
        &[DOCUMENT, RANGE],
        Shape::DocumentRange,
    ),
    tool(
        "sas_semantic_tokens",
        "Semantic tokens",
        Some("textDocument/semanticTokens/full"),
        "Returns the semantic tokens of a document.",
        &[DOCUMENT],
        Shape::Document,
    ),
    tool(
        "sas_semantic_tokens_delta",
        "Semantic tokens delta",
        Some("textDocument/semanticTokens/full/delta"),
        "Returns the changes of the semantic tokens of a document since an earlier result.",
        &[DOCUMENT, &[PREVIOUS_RESULT_ID]],
        Shape::SemanticTokensDelta,
    ),
    tool(
        "sas_semantic_tokens_range",
        "Semantic tokens of a range",
        Some("textDocument/semanticTokens/range"),
        "Returns the semantic tokens of a range of a document.",
        &[DOCUMENT, RANGE],
        Shape::DocumentRange,
    ),
    tool(
        "sas_diagnostics",
        "Diagnostics",
        None,
        "Returns the diagnostics of a document, the array that the language server publishes with textDocument/publishDiagnostics.",
        &[DOCUMENT],
        Shape::Diagnostics,
    ),
];

impl Tool {
    /// Returns the parameter groups of the tool, with the encoding parameter at the end for the tools of the language
    /// server.
    pub fn params(&self) -> Vec<&'static [Param]> {
        let mut groups = self.groups.to_vec();
        if self.agent().is_none() {
            groups.push(std::slice::from_ref(&ENCODING));
        }
        groups
    }

    /// Returns the kind of a tool of the agent surface.
    pub fn agent(&self) -> Option<AgentTool> {
        match self.shape {
            Shape::Agent(tool) => Some(tool),
            _ => None,
        }
    }

    /// Returns the object of the tool in the result of `tools/list`.
    pub fn listing(&self) -> Value {
        json!({
            "name": self.name,
            "title": self.title,
            "description": self.description(),
            "inputSchema": input_schema(&self.params()),
            "annotations": { "readOnlyHint": true },
        })
    }

    /// Returns the description, which names the LSP method and, for the semantic token tools, the legend.
    fn description(&self) -> String {
        let mut text = self.summary.to_string();
        if let Some(method) = self.method {
            text.push_str(&format!(" Calls the LSP request {method} and returns its result unchanged."));
        }
        if self.name.starts_with("sas_semantic_tokens") {
            let legend = semantic::legend();
            let types: Vec<&str> = legend.token_types.iter().map(|kind| kind.as_str()).collect();
            let modifiers: Vec<&str> = legend.token_modifiers.iter().map(|modifier| modifier.as_str()).collect();
            text.push_str(&format!(
                " The data holds five integers per token. The token types are {}. The token modifiers are {}.",
                types.join(","),
                modifiers.join(",")
            ));
        }
        text
    }

    /// Returns the LSP parameters of the request of the tool from the checked arguments and the URI of the file.
    ///
    /// An integer beyond the range of LSP integers, which are unsigned 32 bit integers, becomes the largest LSP
    /// integer. A character offset is then clamped to the end of its line as any offset beyond the line is. A line
    /// beyond that range never gets here, because it is at or after the line count of the document.
    pub fn request_params(&self, arguments: &Arguments, uri: &str) -> Value {
        let largest = u64::from(u32::MAX);
        let argument = |name: &str| match arguments.get(name) {
            Some(value) if value.as_u64().is_some_and(|number| number > largest) => Value::from(largest),
            Some(value) => value.clone(),
            None => Value::Null,
        };
        let document = json!({ "textDocument": { "uri": uri } });
        let position = json!({ "line": argument("line"), "character": argument("character") });
        let range = json!({
            "start": { "line": argument("start_line"), "character": argument("start_character") },
            "end": { "line": argument("end_line"), "character": argument("end_character") },
        });
        let options = json!({ "tabSize": argument("tab_size"), "insertSpaces": argument("insert_spaces") });
        let with = |mut base: Value, entries: &[(&str, Value)]| {
            for (key, value) in entries {
                base[*key] = value.clone();
            }
            base
        };
        let at = with(document.clone(), &[("position", position.clone())]);
        match self.shape {
            Shape::Position => at,
            // An agent tool builds its requests itself.
            Shape::Document | Shape::Diagnostics | Shape::Agent(_) => document,
            Shape::References => {
                with(at, &[("context", json!({ "includeDeclaration": argument("include_declaration") }))])
            }
            Shape::WorkspaceSymbols => json!({ "query": argument("query") }),
            Shape::CodeActions => {
                with(document, &[("range", range), ("context", json!({ "diagnostics": argument("diagnostics") }))])
            }
            Shape::Format => with(document, &[("options", options)]),
            Shape::FormatRange => with(document, &[("range", range), ("options", options)]),
            Shape::FormatOnType => with(at, &[("ch", argument("ch")), ("options", options)]),
            Shape::Rename => with(at, &[("newName", argument("new_name"))]),
            Shape::SelectionRange => with(document, &[("positions", json!([position]))]),
            Shape::Item => json!({ "item": argument("item") }),
            Shape::DocumentRange => with(document, &[("range", range)]),
            Shape::SemanticTokensDelta => with(document, &[("previousResultId", argument("previous_result_id"))]),
        }
    }
}

/// Returns the tool with a name.
pub fn find(name: &str) -> Option<&'static Tool> {
    AGENT_TOOLS.iter().chain(TOOLS.iter()).find(|tool| tool.name == name)
}

/// Returns the result of `tools/list`.
pub fn list(legacy: bool) -> Value {
    let tools = AGENT_TOOLS.iter().chain(TOOLS.iter().filter(|_| legacy));
    json!({ "tools": tools.map(Tool::listing).collect::<Vec<_>>() })
}
