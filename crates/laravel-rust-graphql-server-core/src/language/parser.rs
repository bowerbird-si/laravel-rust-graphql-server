//! Parser translated from webonyx/graphql-php 15.54.6 (MIT).
use super::{SyntaxError, Token};

/// Optional syntax extensions. A zero budget uses the request default.
#[derive(Debug, Default, Clone, Copy)]
pub struct Options {
    /// Omit source locations from nodes.
    pub no_location: bool,
    /// Allow empty field lists on object and interface definitions.
    pub allow_legacy_sdl_empty_fields: bool,
    /// Accept implemented interface names without ampersands.
    pub allow_legacy_sdl_implements_interfaces: bool,
    /// Allow variables on fragment definitions.
    pub experimental_fragment_variables: bool,
    /// Limit the depth of nested types, values and selections.
    pub recursion_limit: usize,
    /// Maximum significant tokens.
    pub max_tokens: usize,
}
/// Ordered syntax tree, with child roles following the PHP node property names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    /// AST class name without the Node suffix.
    pub kind: String,
    /// Token value, operation or SDL keyword.
    pub value: String,
    /// Property on the parent.
    pub role: &'static str,
    /// Block string flag.
    pub block: bool,
    /// Repeatable directive flag.
    pub repeatable: bool,
    /// First token with the end adjusted to the node's extent.
    pub loc: Option<Token>,
    /// Children in source order.
    pub children: Vec<Node>,
}
impl Node {
    /// First child occupying a grammar role.
    pub fn child(&self, role: &str) -> Option<&Node> {
        self.children.iter().find(|c| c.role == role)
    }
    fn add(&mut self, role: &'static str, mut child: Node) {
        child.role = role;
        self.children.push(child)
    }
}
type Result<T> = std::result::Result<T, SyntaxError>;
struct Parser {
    options: Options,
    tokens: Vec<Token>,
    i: usize,
    lex_error: Option<SyntaxError>,
}
impl Token {
    /// Token representation used by syntax errors.
    pub fn description(&self) -> String {
        match self.kind.as_str() {
            "Name" | "String" | "BlockString" | "Int" | "Float" => {
                format!("{} \"{}\"", self.kind, self.value)
            }
            _ => self.kind.clone(),
        }
    }
    fn error(&self, msg: impl std::fmt::Display) -> SyntaxError {
        SyntaxError {
            message: format!("Syntax Error: {msg}"),
            position: self.start,
            line: self.line,
            column: self.column,
        }
    }
}
impl Parser {
    fn cur(&self) -> &Token {
        &self.tokens[self.i]
    }
    fn at(&self, k: &str) -> bool {
        let t = self.cur();
        t.kind == k || t.kind == "Name" && k.starts_with(|c: char| c.is_ascii_lowercase()) && t.value == k
    }
    fn skip(&mut self, k: &str) -> bool {
        if !self.at(k) {
            return false;
        }
        self.i += 1;
        true
    }
    fn unexpected(&self) -> SyntaxError {
        self.cur()
            .error(format!("Unexpected {}", self.cur().description()))
    }
    fn need(&mut self, k: &str) -> Result<()> {
        if self.skip(k) {
            return Ok(());
        }
        let kind = if k == "on" { "\"on\"" } else { k };
        Err(self
            .cur()
            .error(format!("Expected {kind}, found {}", self.cur().description())))
    }
    fn node(&self, k: &str) -> Node {
        Node {
            kind: k.into(),
            value: String::new(),
            role: "",
            block: false,
            repeatable: false,
            loc: (!self.options.no_location).then(|| self.cur().clone()),
            children: Vec::new(),
        }
    }
    fn finish(&self, mut n: Node) -> Node {
        if let Some(t) = &mut n.loc
            && self.i > 0
        {
            t.end = self.tokens[self.i - 1].end
        }
        n
    }
    fn check(&self, d: usize) -> Result<()> {
        if d >= self.options.recursion_limit {
            return Err(self.cur().error(format!("Recursion depth limit of {d} exceeded")));
        }
        Ok(())
    }
    fn name(&mut self) -> Result<Node> {
        let mut n = self.node("Name");
        n.value = self.cur().value.clone();
        self.need("Name")?;
        Ok(n)
    }
    fn named(&mut self) -> Result<Node> {
        let mut n = self.node("NamedType");
        n.add("name", self.name()?);
        Ok(self.finish(n))
    }
    fn variable(&mut self) -> Result<Node> {
        let mut n = self.node("Variable");
        self.need("$")?;
        n.add("name", self.name()?);
        Ok(self.finish(n))
    }
    fn typ(&mut self, d: usize) -> Result<Node> {
        self.check(d)?;
        let mut outer = self.node("NonNullType");
        let mut n = self.node("ListType");
        if self.skip("[") {
            n.add("type", self.typ(d + 1)?);
            self.need("]")?;
            n = self.finish(n)
        } else {
            n = self.named()?
        }
        if self.skip("!") {
            outer.add("type", n);
            return Ok(self.finish(outer));
        }
        Ok(n)
    }
    fn value(&mut self, constant: bool, d: usize) -> Result<Node> {
        self.check(d)?;
        let t = self.cur();
        let mut n = self.node("");
        match t.kind.as_str() {
            "$" if !constant => return self.variable(),
            "[" => {
                self.i += 1;
                n.kind = "ListValue".into();
                while !self.skip("]") {
                    n.add("values", self.value(constant, d + 1)?)
                }
            }
            "{" => {
                self.i += 1;
                n.kind = "ObjectValue".into();
                while !self.skip("}") {
                    n.add("fields", self.pair("ObjectField", constant, d + 1)?)
                }
            }
            "Int" | "Float" | "Name" | "BlockString" | "String" => {
                n.value = t.value.clone();
                n.block = t.kind == "BlockString";
                n.kind = match t.kind.as_str() {
                    "Int" => "IntValue",
                    "Float" => "FloatValue",
                    "Name" => match t.value.as_str() {
                        "true" | "false" => "BooleanValue",
                        "null" => "NullValue",
                        _ => "EnumValue",
                    },
                    _ => "StringValue",
                }
                .into();
                self.i += 1;
            }
            _ => return Err(self.unexpected()),
        }
        Ok(self.finish(n))
    }
    fn pair(&mut self, k: &str, constant: bool, d: usize) -> Result<Node> {
        let mut n = self.node(k);
        n.add("name", self.name()?);
        self.need(":")?;
        n.add("value", self.value(constant, d)?);
        Ok(self.finish(n))
    }
    fn args(&mut self, n: &mut Node, constant: bool, d: usize) -> Result<()> {
        if self.skip("(") {
            loop {
                n.add("arguments", self.pair("Argument", constant, d)?);
                if self.skip(")") {
                    break;
                }
            }
        }
        Ok(())
    }
    fn directives(&mut self, n: &mut Node, constant: bool, d: usize) -> Result<()> {
        while self.at("@") {
            let mut dir = self.node("Directive");
            self.i += 1;
            dir.add("name", self.name()?);
            self.args(&mut dir, constant, d)?;
            n.add("directives", self.finish(dir))
        }
        Ok(())
    }
    fn variables(&mut self, n: &mut Node) -> Result<()> {
        if self.skip("(") {
            loop {
                let mut v = self.node("VariableDefinition");
                v.add("variable", self.variable()?);
                self.need(":")?;
                v.add("type", self.typ(0)?);
                if self.skip("=") {
                    v.add("defaultValue", self.value(true, 0)?)
                }
                self.directives(&mut v, true, 0)?;
                n.add("variableDefinitions", self.finish(v));
                if self.skip(")") {
                    break;
                }
            }
        }
        Ok(())
    }
    fn selection(&mut self, d: usize) -> Result<Node> {
        self.check(d)?;
        let mut n = self.node("SelectionSet");
        self.need("{")?;
        loop {
            let mut f = self.node("Field");
            if self.skip("...") {
                f.kind = "InlineFragment".into();
                if self.skip("on") {
                    f.add("typeCondition", self.named()?)
                } else if self.at("Name") {
                    f.kind = "FragmentSpread".into();
                    f.add("name", self.name()?)
                }
            } else {
                let mut a = self.name()?;
                if self.skip(":") {
                    f.add("alias", a);
                    a = self.name()?
                }
                f.add("name", a);
                self.args(&mut f, false, d + 1)?
            }
            self.directives(&mut f, false, d + 1)?;
            if f.kind == "InlineFragment" || f.kind == "Field" && self.at("{") {
                f.add("selectionSet", self.selection(d + 1)?)
            }
            n.add("selections", self.finish(f));
            if self.skip("}") {
                break;
            }
        }
        Ok(self.finish(n))
    }
    fn definition(&mut self) -> Result<Node> {
        let mut n = self.node("OperationDefinition");
        if self.at("{") {
            n.value = "query".into()
        } else if self.at("query") || self.at("mutation") || self.at("subscription") {
            n.value = self.cur().value.clone();
            self.i += 1;
            if self.at("Name") {
                n.add("name", self.name()?)
            }
            self.variables(&mut n)?;
            self.directives(&mut n, false, 0)?
        } else if self.skip("fragment") {
            n.kind = "FragmentDefinition".into();
            if self.at("on") {
                return Err(self.unexpected());
            }
            n.add("name", self.name()?);
            if self.options.experimental_fragment_variables {
                self.variables(&mut n)?
            }
            self.need("on")?;
            n.add("typeCondition", self.named()?);
            self.directives(&mut n, false, 0)?
        } else {
            return self.schema();
        }
        n.add("selectionSet", self.selection(0)?);
        Ok(self.finish(n))
    }
    fn desc(&mut self, n: &mut Node) -> Result<()> {
        if self.at("String") || self.at("BlockString") {
            n.add("description", self.value(true, 0)?)
        }
        Ok(())
    }
    fn input(&mut self) -> Result<Node> {
        let mut n = self.node("InputValueDefinition");
        self.desc(&mut n)?;
        n.add("name", self.name()?);
        self.need(":")?;
        n.add("type", self.typ(0)?);
        if self.skip("=") {
            n.add("defaultValue", self.value(true, 0)?)
        }
        self.directives(&mut n, true, 0)?;
        Ok(self.finish(n))
    }
    fn arg_defs(&mut self, n: &mut Node) -> Result<()> {
        if self.skip("(") {
            loop {
                n.add("arguments", self.input()?);
                if self.skip(")") {
                    break;
                }
            }
        }
        Ok(())
    }
    fn schema(&mut self) -> Result<Node> {
        let mut n = self.node("");
        let ext = self.skip("extend");
        if !ext {
            self.desc(&mut n)?
        }
        if !self.at("Name") {
            return Err(self.unexpected());
        }
        n.value = self.cur().value.clone();
        let k = n.value.clone();
        let kind = match k.as_str() {
            "schema" => "Schema",
            "scalar" => "ScalarType",
            "type" => "ObjectType",
            "interface" => "InterfaceType",
            "input" => "InputObjectType",
            "union" => "UnionType",
            "enum" => "EnumType",
            "directive" if !ext => "Directive",
            _ => return Err(self.unexpected()),
        };
        self.i += 1;
        n.kind = format!("{kind}{}", if ext { "Extension" } else { "Definition" });
        if k == "directive" {
            self.need("@")?
        }
        if k != "schema" {
            n.add("name", self.name()?)
        }
        if k == "directive" {
            self.arg_defs(&mut n)?;
            n.repeatable = self.skip("repeatable");
            self.need("on")?;
            self.skip("|");
            loop {
                if self.at("Name")
                    && !matches!(
                        self.cur().value.as_str(),
                        "QUERY"
                            | "MUTATION"
                            | "SUBSCRIPTION"
                            | "FIELD"
                            | "FRAGMENT_DEFINITION"
                            | "FRAGMENT_SPREAD"
                            | "INLINE_FRAGMENT"
                            | "VARIABLE_DEFINITION"
                            | "SCHEMA"
                            | "SCALAR"
                            | "OBJECT"
                            | "FIELD_DEFINITION"
                            | "ARGUMENT_DEFINITION"
                            | "INTERFACE"
                            | "UNION"
                            | "ENUM"
                            | "ENUM_VALUE"
                            | "INPUT_OBJECT"
                            | "INPUT_FIELD_DEFINITION"
                    )
                {
                    return Err(self.unexpected());
                }
                n.add("locations", self.name()?);
                if !self.skip("|") {
                    break;
                }
            }
            return Ok(self.finish(n));
        }
        let before = n.children.len();
        if matches!(k.as_str(), "type" | "interface") && self.skip("implements") {
            self.skip("&");
            loop {
                n.add("interfaces", self.named()?);
                if !(self.skip("&") || self.options.allow_legacy_sdl_implements_interfaces && self.at("Name"))
                {
                    break;
                }
            }
        }
        self.directives(&mut n, true, 0)?;
        if k == "union" && self.skip("=") {
            self.skip("|");
            loop {
                n.add("types", self.named()?);
                if !self.skip("|") {
                    break;
                }
            }
        }
        if matches!(k.as_str(), "schema" | "input" | "enum" | "interface" | "type")
            && (k == "schema" && !ext || self.at("{"))
        {
            self.need("{")?;
            if !(self.options.allow_legacy_sdl_empty_fields
                && matches!(k.as_str(), "type" | "interface")
                && self.skip("}"))
            {
                loop {
                    match k.as_str() {
                        "schema" => {
                            let mut m = self.node("OperationTypeDefinition");
                            if self.at("Name")
                                && !matches!(self.cur().value.as_str(), "query" | "mutation" | "subscription")
                            {
                                return Err(self.unexpected());
                            }
                            m.value = self.cur().value.clone();
                            self.need("Name")?;
                            self.need(":")?;
                            m.add("type", self.named()?);
                            n.add("operationTypes", self.finish(m))
                        }
                        "input" => n.add("fields", self.input()?),
                        _ => {
                            let mut f = self.node("FieldDefinition");
                            self.desc(&mut f)?;
                            f.add("name", self.name()?);
                            let role = if k == "enum" {
                                f.kind = "EnumValueDefinition".into();
                                "values"
                            } else {
                                self.arg_defs(&mut f)?;
                                self.need(":")?;
                                f.add("type", self.typ(0)?);
                                "fields"
                            };
                            self.directives(&mut f, true, 0)?;
                            n.add(role, self.finish(f))
                        }
                    }
                    if self.skip("}") {
                        break;
                    }
                }
            }
        }
        if ext && n.children.len() == before {
            return Err(self.unexpected());
        }
        Ok(self.finish(n))
    }
    fn root(&mut self, mode: &str) -> Result<Node> {
        let n = match mode {
            "value" => self.value(false, 0)?,
            "type" => self.typ(0)?,
            _ => {
                let mut n = self.node("Document");
                loop {
                    n.add("definitions", self.definition()?);
                    if self.at("<EOF>") {
                        break;
                    }
                }
                if let Some(t) = &mut n.loc {
                    t.start = 0;
                    t.line = 0;
                    t.column = 0;
                    t.end = self.cur().end
                }
                n
            }
        };
        self.need("<EOF>")?;
        Ok(n)
    }
}
fn read(source: &str, mut options: Options, mode: &str) -> Result<Node> {
    if options.recursion_limit == 0 || options.recursion_limit > 48 {
        options.recursion_limit = 48
    }
    let (mut tokens, lex_error) = super::scan(source, options.max_tokens, mode == "schema");
    let mode = if mode == "schema" { "document" } else { mode };
    tokens.retain(|t| t.kind != "Comment");
    if let Some(e) = &lex_error {
        tokens.push(Token {
            kind: "<Invalid>".into(),
            value: String::new(),
            start: e.position,
            end: e.position,
            line: e.line,
            column: e.column,
        })
    }
    let omit = options.no_location;
    options.no_location = false;
    let mut p = Parser {
        options,
        tokens,
        i: 0,
        lex_error,
    };
    let result = p.root(mode);
    if let Some(e) = p.lex_error
        && p.i + 1 == p.tokens.len()
    {
        return Err(e);
    }
    let mut tree = result?;
    if mode == "document" {
        super::depth::check(&tree, options.recursion_limit)?
    }
    fn clear(n: &mut Node) {
        n.loc = None;
        for child in &mut n.children {
            clear(child)
        }
    }
    if omit {
        clear(&mut tree)
    }
    Ok(tree)
}
/// Parse trusted schema source without request size limits.
pub fn parse_schema(source: &str) -> Result<Node> {
    read(source, Options::default(), "schema")
}
/// Parse an executable document or SDL.
pub fn parse(source: &str, options: Options) -> Result<Node> {
    read(source, options, "document")
}
/// Parse a type reference.
pub fn parse_type(source: &str, options: Options) -> Result<Node> {
    read(source, options, "type")
}
/// Parse a literal or variable.
pub fn parse_value(source: &str, options: Options) -> Result<Node> {
    read(source, options, "value")
}
