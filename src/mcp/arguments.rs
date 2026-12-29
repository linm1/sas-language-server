//! The parameters of the tools, their JSON schemas and the check of the arguments of a call.

use serde_json::{Map, Value, json};

/// The arguments of a call after the check, with the default of every parameter that the call leaves out.
pub type Arguments = Map<String, Value>;

/// The JSON type, the constraints and the default of a parameter. A parameter without a default is required.
#[derive(Clone, Copy)]
pub enum Kind {
    /// A path or a `file:` URI.
    File,
    /// A JSON number without a fractional part, at least `minimum` and at most `maximum` when it is given.
    Integer {
        minimum: u64,
        maximum: Option<u64>,
        default: Option<u64>,
    },
    Boolean {
        default: Option<bool>,
    },
    Text {
        default: Option<&'static str>,
    },
    /// The position encoding, `utf-16` by default or `utf-8`.
    Encoding,
    Object,
    /// An array of objects, empty by default.
    Objects,
    /// An array of strings, empty by default.
    Strings,
    /// A string or an array of strings.
    TextOrStrings,
    /// A parameter that a call can leave out and that then has no value.
    Optional(&'static Kind),
}

/// A parameter of a tool.
pub struct Param {
    pub name: &'static str,
    pub kind: Kind,
    pub description: &'static str,
}

/// The names of the position encodings in the order of the schema.
pub const ENCODINGS: [&str; 2] = ["utf-16", "utf-8"];

/// The encoding parameter that every tool takes.
pub const ENCODING: Param = Param {
    name: "encoding",
    kind: Kind::Encoding,
    description: "The unit of every character offset in the arguments and in the result. utf-16 counts UTF-16 code units and utf-8 counts bytes.",
};

impl Param {
    /// Returns the default value, or nothing when the parameter is required.
    fn default(&self) -> Option<Value> {
        match self.kind {
            Kind::File | Kind::Object | Kind::TextOrStrings => None,
            Kind::Integer { default, .. } => default.map(Value::from),
            Kind::Boolean { default } => default.map(Value::from),
            Kind::Text { default } => default.map(Value::from),
            Kind::Encoding => Some(Value::from(ENCODINGS[0])),
            Kind::Objects | Kind::Strings => Some(json!([])),
            Kind::Optional(_) => None,
        }
    }

    /// Returns the kind of the values of the parameter.
    fn value_kind(&self) -> Kind {
        match self.kind {
            Kind::Optional(kind) => *kind,
            kind => kind,
        }
    }

    /// Returns the JSON schema of the parameter.
    fn schema(&self) -> Value {
        let mut schema = match self.value_kind() {
            Kind::File | Kind::Text { .. } => json!({ "type": "string" }),
            Kind::Integer { minimum, maximum: None, .. } => json!({ "type": "integer", "minimum": minimum }),
            Kind::Integer { minimum, maximum: Some(maximum), .. } => {
                json!({ "type": "integer", "minimum": minimum, "maximum": maximum })
            }
            Kind::Boolean { .. } => json!({ "type": "boolean" }),
            Kind::Encoding => json!({ "type": "string", "enum": ENCODINGS }),
            Kind::Object => json!({ "type": "object" }),
            Kind::Objects => json!({ "type": "array", "items": { "type": "object" } }),
            Kind::Strings => json!({ "type": "array", "items": { "type": "string" } }),
            Kind::TextOrStrings => json!({ "type": ["string", "array"], "items": { "type": "string" } }),
            Kind::Optional(_) => json!({}),
        };
        if let Some(default) = self.default() {
            schema["default"] = default;
        }
        schema["description"] = Value::from(self.description);
        schema
    }

    /// Returns the value of an argument when it has the type of the parameter and meets its constraints. An integer
    /// is returned as an unsigned 64 bit integer.
    fn accept(&self, value: &Value) -> Option<Value> {
        match self.value_kind() {
            Kind::Integer { minimum, maximum, .. } => integer(value)
                .filter(|number| *number >= minimum && maximum.is_none_or(|maximum| *number <= maximum))
                .map(Value::from),
            _ => self.accepts(value).then(|| value.clone()),
        }
    }

    /// Returns true when a value that is not an integer has the type of the parameter and meets its constraints.
    fn accepts(&self, value: &Value) -> bool {
        match self.value_kind() {
            Kind::File | Kind::Text { .. } => value.is_string(),
            Kind::Integer { .. } => false,
            Kind::Boolean { .. } => value.is_boolean(),
            Kind::Encoding => value.as_str().is_some_and(|name| ENCODINGS.contains(&name)),
            Kind::Object => value.is_object(),
            Kind::Objects => value.as_array().is_some_and(|items| items.iter().all(Value::is_object)),
            Kind::Strings => value.as_array().is_some_and(|items| items.iter().all(Value::is_string)),
            Kind::TextOrStrings => {
                value.is_string() || value.as_array().is_some_and(|items| items.iter().all(Value::is_string))
            }
            Kind::Optional(_) => false,
        }
    }

    /// Returns the text that says which values the parameter accepts.
    fn expectation(&self) -> String {
        match self.value_kind() {
            Kind::File => "a string with a path or a file: URI".to_string(),
            Kind::Text { .. } => "a string".to_string(),
            Kind::Integer { minimum, maximum: None, .. } => format!("an integer of at least {minimum}"),
            Kind::Integer { minimum, maximum: Some(maximum), .. } => format!("an integer from {minimum} to {maximum}"),
            Kind::Boolean { .. } => "true or false".to_string(),
            Kind::Encoding => format!("\"{}\" or \"{}\"", ENCODINGS[0], ENCODINGS[1]),
            Kind::Object => "an object".to_string(),
            Kind::Objects => "an array of objects".to_string(),
            Kind::Strings => "an array of strings".to_string(),
            Kind::TextOrStrings => "a string or an array of strings".to_string(),
            Kind::Optional(_) => "left out".to_string(),
        }
    }
}

/// Returns the integer of a JSON number without a fractional part, so that `1.0` is 1. A number that is too large
/// for an unsigned 64 bit integer gives `u64::MAX`, which is above every range of the parameters. A negative number
/// or a number with a fractional part gives nothing.
fn integer(value: &Value) -> Option<u64> {
    if let Some(number) = value.as_u64() {
        return Some(number);
    }
    let number = value.as_f64().filter(|number| number.is_finite() && number.fract() == 0.0 && *number >= 0.0)?;
    // The conversion saturates, so a number beyond the range of u64 becomes u64::MAX.
    Some(number as u64)
}

/// Returns the input schema of a tool with the parameters of its groups.
pub fn input_schema(groups: &[&[Param]]) -> Value {
    let params = || groups.iter().flat_map(|group| group.iter());
    let properties: Map<String, Value> = params().map(|param| (param.name.to_string(), param.schema())).collect();
    let required: Vec<&str> = params()
        .filter(|param| param.default().is_none() && !matches!(param.kind, Kind::Optional(_)))
        .map(|param| param.name)
        .collect();
    json!({ "type": "object", "properties": properties, "required": required })
}

/// Checks the arguments of a call against the parameters of the groups and returns them with the defaults filled
/// in. Arguments that no parameter names are left out.
pub fn check(groups: &[&[Param]], arguments: &Map<String, Value>) -> Result<Arguments, String> {
    let mut checked = Arguments::new();
    for param in groups.iter().flat_map(|group| group.iter()) {
        let value = match arguments.get(param.name) {
            Some(value) => param
                .accept(value)
                .ok_or_else(|| format!("Invalid arguments: `{}` must be {}.", param.name, param.expectation()))?,
            None if matches!(param.kind, Kind::Optional(_)) => continue,
            None => param.default().ok_or_else(|| format!("Invalid arguments: `{}` is required.", param.name))?,
        };
        checked.insert(param.name.to_string(), value);
    }
    Ok(checked)
}

#[cfg(test)]
mod tests {
    use super::{ENCODING, Kind, Param, check, input_schema};
    use serde_json::json;

    const LINE: Param =
        Param { name: "line", kind: Kind::Integer { minimum: 0, maximum: None, default: None }, description: "x" };

    #[test]
    fn fills_defaults_and_reports_the_first_wrong_argument() {
        let groups: &[&[Param]] = &[&[LINE], &[ENCODING]];
        let checked = check(groups, json!({ "line": 3, "other": 1 }).as_object().unwrap()).unwrap();
        assert_eq!(serde_json::Value::Object(checked), json!({ "line": 3, "encoding": "utf-16" }));
        let missing = check(groups, json!({}).as_object().unwrap()).unwrap_err();
        assert!(missing.starts_with("Invalid arguments: `line` is required"), "{missing}");
        let checked = check(groups, json!({ "line": 3.0 }).as_object().unwrap()).unwrap();
        assert_eq!(checked["line"], json!(3));
        for wrong in [json!("3"), json!(-1), json!(1.5)] {
            let error = check(groups, json!({ "line": wrong }).as_object().unwrap()).unwrap_err();
            assert!(error.starts_with("Invalid arguments: `line`"), "{error}");
        }
        let schema = input_schema(groups);
        assert_eq!(schema["required"], json!(["line"]));
        assert_eq!(schema["properties"]["encoding"]["default"], "utf-16");
    }
}
