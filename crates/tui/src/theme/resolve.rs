//! Turns an expanded theme definition into colours: hue scales first, then every token group, following `$` references
//! with cycle detection. The dialog and footer surfaces are built the same way on top of the base tokens.

use std::collections::{BTreeMap, HashMap};

use serde_json::Value;

use super::error::ThemeError;
use super::expand::contextualize;
use super::schema::STEP_KEYS;
use super::{
    Actions, BackgroundColors, DiffColors, Feedback, FeedbackText, FindColors, HueScale,
    MarkdownColors, Object, Raised, StatefulColor, SyntaxColors, TextColors, Theme, Tokens,
};
use crate::color::Rgba;

const STATE_KEYS: [&str; 6] = ["base", "disabled", "pressed", "focused", "selected", "hovered"];
const KINDS: [&str; 4] = ["error", "warning", "success", "info"];

/// A resolved value: a colour or a record of resolved values.
#[derive(Debug, Clone)]
enum Node {
    Color(Rgba),
    Record(BTreeMap<String, Node>),
}

/// Resolves a theme's hue scales. Each scale becomes nine colours; an alias copies the scale it names.
pub(crate) fn resolve_hues(definition: &Value) -> Result<BTreeMap<String, HueScale>, ThemeError> {
    let source = definition.as_object().ok_or_else(|| ThemeError::HueNotFound("hue".to_owned()))?;
    let mut resolved = HashMap::new();
    for name in source.keys() {
        hue_scale(source, name, &mut Vec::new(), &mut resolved)?;
    }
    Ok(resolved.into_iter().collect())
}

fn hue_scale(
    source: &Object,
    name: &str,
    stack: &mut Vec<String>,
    resolved: &mut HashMap<String, HueScale>,
) -> Result<HueScale, ThemeError> {
    if let Some(hit) = resolved.get(name) {
        return Ok(*hit);
    }
    if stack.iter().any(|entry| entry == name) {
        let chain: Vec<&str> =
            stack.iter().map(String::as_str).chain(std::iter::once(name)).collect();
        return Err(ThemeError::CircularHue(chain.join(" -> ")));
    }
    let scale = match source.get(name) {
        Some(Value::String(alias)) => {
            let target = alias
                .strip_prefix("$hue.")
                .filter(|target| !target.is_empty())
                .ok_or_else(|| ThemeError::HueAliasTarget(alias.clone()))?;
            if !source.contains_key(target) {
                return Err(ThemeError::HueAliasMissing(alias.clone()));
            }
            stack.push(name.to_owned());
            let scale = hue_scale(source, target, stack, resolved);
            stack.pop();
            scale?
        }
        Some(Value::Object(steps)) => scale_colors(name, steps)?,
        _ => return Err(ThemeError::HueNotFound(name.to_owned())),
    };
    resolved.insert(name.to_owned(), scale);
    Ok(scale)
}

fn scale_colors(name: &str, steps: &Object) -> Result<HueScale, ThemeError> {
    let mut scale = [Rgba::TRANSPARENT; 9];
    for (index, step) in STEP_KEYS.iter().enumerate() {
        let color = steps.get(*step).and_then(Value::as_str).and_then(Rgba::from_hex);
        scale[index] = color.ok_or_else(|| ThemeError::InvalidHueColor {
            name: name.to_owned(),
            step: step.parse().unwrap_or_default(),
        })?;
    }
    for key in steps.keys() {
        if !STEP_KEYS.contains(&key.as_str()) {
            return Err(ThemeError::UnknownHueStep { name: name.to_owned(), step: key.clone() });
        }
    }
    Ok(scale)
}

/// The hue scales as the text the reference resolver reads, so `$hue.<name>.<step>` finds a colour.
pub(crate) fn hue_source_value(hue: &BTreeMap<String, HueScale>) -> Value {
    hue.iter()
        .map(|(name, scale)| {
            let steps = STEP_KEYS
                .iter()
                .zip(scale.iter())
                .map(|(step, color)| ((*step).to_owned(), Value::String(color.to_hex())))
                .collect();
            (name.clone(), Value::Object(steps))
        })
        .collect::<Object>()
        .into()
}

/// The tokens of one surface, picked from the expanded definition.
pub(crate) fn tokens(definition: &Object) -> Object {
    let keys = ["text", "background", "border", "scrollbar", "diff", "find", "syntax", "markdown"];
    keys.iter()
        .filter_map(|key| definition.get(*key).map(|value| ((*key).to_owned(), value.clone())))
        .collect()
}

/// Resolves one whole theme: the base, then its dialog and footer surfaces (dialog first, as the errors come in that
/// order in the TypeScript code).
pub(crate) fn resolve_expanded(definition: &Object) -> Result<Theme, ThemeError> {
    let hue = resolve_hues(definition.get("hue").unwrap_or(&Value::Null))?;
    let categorical = definition
        .get("categorical")
        .and_then(Value::as_array)
        .ok_or_else(|| ThemeError::InvalidValue("categorical".to_owned()))?
        .iter()
        .map(|item| {
            let name = item.as_str().unwrap_or_default();
            if hue.contains_key(name) {
                Ok(name.to_owned())
            } else {
                Err(ThemeError::CategoricalNotFound(name.to_owned()))
            }
        })
        .collect::<Result<Vec<String>, ThemeError>>()?;
    let hue_text = hue_source_value(&hue);
    let base_tokens = tokens(definition);
    let dialog_def = definition.get("@dialog").and_then(Value::as_object);
    let dialog_tokens = match dialog_def {
        Some(dialog) => contextualize(&base_tokens, &tokens(dialog)),
        None => base_tokens.clone(),
    };
    let dialog = resolve_surface(&dialog_tokens, &hue_text)?;
    let footer =
        match dialog_def.and_then(|dialog| dialog.get("@footer")).and_then(Value::as_object) {
            Some(footer) => resolve_surface(&contextualize(&dialog_tokens, footer), &hue_text)?,
            None => dialog,
        };
    let base = resolve_surface(&base_tokens, &hue_text)?;
    Ok(Theme { base, dialog, footer, hue, categorical })
}

/// Resolves the tokens of one surface and reads them into the flat colour struct.
fn resolve_surface(tokens: &Object, hue_text: &Value) -> Result<Tokens, ThemeError> {
    let mut resolver = Resolver { hue: hue_text, source: tokens, cache: HashMap::new() };
    let mut stack = Vec::new();
    let root = resolver.resolve_map(tokens, &mut stack)?;
    read_tokens(&root)
}

struct Resolver<'a> {
    hue: &'a Value,
    source: &'a Object,
    cache: HashMap<String, Rgba>,
}

impl Resolver<'_> {
    fn resolve_map(
        &mut self,
        entries: &Object,
        stack: &mut Vec<String>,
    ) -> Result<BTreeMap<String, Node>, ThemeError> {
        let mut out = BTreeMap::new();
        for (key, item) in entries {
            let node = self.resolve_value(item, key, stack)?;
            out.insert(resolved_key(key), node);
        }
        Ok(out)
    }

    fn resolve_value(
        &mut self,
        value: &Value,
        path: &str,
        stack: &mut Vec<String>,
    ) -> Result<Node, ThemeError> {
        match value {
            Value::String(text) => self.resolve_color(text, path, stack).map(Node::Color),
            Value::Object(entries) => {
                let mut out = BTreeMap::new();
                for (key, item) in entries {
                    let child = format!("{path}.{key}");
                    let node = self.resolve_value(item, &child, stack)?;
                    out.insert(resolved_key(key), node);
                }
                Ok(Node::Record(out))
            }
            _ => Err(ThemeError::InvalidValue(path.to_owned())),
        }
    }

    fn resolve_color(
        &mut self,
        text: &str,
        path: &str,
        stack: &mut Vec<String>,
    ) -> Result<Rgba, ThemeError> {
        if text == "transparent" {
            return Ok(Rgba::TRANSPARENT);
        }
        if let Some(color) = Rgba::from_hex(text) {
            return Ok(color);
        }
        let Some(target) = text.strip_prefix('$') else {
            return Err(ThemeError::InvalidColor { value: text.to_owned(), path: path.to_owned() });
        };
        if let Some(hit) = self.cache.get(target) {
            return Ok(*hit);
        }
        if stack.iter().any(|entry| entry == target) {
            let chain: Vec<&str> =
                stack.iter().map(String::as_str).chain(std::iter::once(target)).collect();
            return Err(ThemeError::CircularReference(chain.join(" -> ")));
        }
        let value = self.read_reference(target)?;
        stack.push(target.to_owned());
        let node = self.resolve_value(&value, target, stack);
        stack.pop();
        match node? {
            Node::Color(color) => {
                self.cache.insert(target.to_owned(), color);
                Ok(color)
            }
            Node::Record(_) => {
                Err(ThemeError::NotAColor { value: text.to_owned(), path: path.to_owned() })
            }
        }
    }

    /// Reads the raw value a reference names: `hue.<name>.<step>` from the hue scales, anything else from the tokens.
    fn read_reference(&self, target: &str) -> Result<Value, ThemeError> {
        let not_found = || ThemeError::ReferenceNotFound(target.to_owned());
        if let Some((name, step)) =
            target.strip_prefix("hue.").and_then(|rest| rest.rsplit_once('.'))
            && !name.is_empty()
            && STEP_KEYS.contains(&step)
        {
            let color =
                self.hue.get(name).and_then(Value::as_object).and_then(|steps| steps.get(step));
            return color.cloned().ok_or_else(not_found);
        }
        // The source also carries the hue scales under `hue`, so `$hue` alone names the whole scale record.
        let mut keys = target.split('.');
        let head = keys.next().unwrap_or_default();
        let mut current = if head == "hue" { Some(self.hue) } else { self.source.get(head) };
        for key in keys {
            current = current.and_then(Value::as_object).and_then(|entries| entries.get(key));
        }
        current.cloned().ok_or_else(not_found)
    }
}

/// `$pressed` and friends become `pressed`; other keys stay as they are.
fn resolved_key(key: &str) -> String {
    match key.strip_prefix('$') {
        Some(state) if STATE_KEYS.contains(&state) => state.to_owned(),
        _ => key.to_owned(),
    }
}

fn record<'a>(
    root: &'a BTreeMap<String, Node>,
    path: &[&str],
) -> Result<&'a BTreeMap<String, Node>, ThemeError> {
    let mut current = root;
    for key in path {
        current = match current.get(*key) {
            Some(Node::Record(next)) => next,
            _ => return Err(ThemeError::InvalidValue((*key).to_owned())),
        };
    }
    Ok(current)
}

fn color(entries: &BTreeMap<String, Node>, key: &str) -> Result<Rgba, ThemeError> {
    match entries.get(key) {
        Some(Node::Color(color)) => Ok(*color),
        _ => Err(ThemeError::InvalidValue(key.to_owned())),
    }
}

/// A stateful colour: every state is present once the base is, so a missing one falls back to the base.
fn stateful(entries: &BTreeMap<String, Node>) -> Result<StatefulColor, ThemeError> {
    let base = color(entries, "base")?;
    let state = |key: &str| match entries.get(key) {
        Some(Node::Color(color)) => *color,
        _ => base,
    };
    Ok(StatefulColor {
        base,
        disabled: state("disabled"),
        pressed: state("pressed"),
        focused: state("focused"),
        selected: state("selected"),
        hovered: state("hovered"),
    })
}

fn actions(entries: &BTreeMap<String, Node>) -> Result<Actions, ThemeError> {
    let variant = |name: &str| match entries.get(name) {
        Some(Node::Record(stateful_entries)) => stateful(stateful_entries),
        _ => Err(ThemeError::InvalidValue(name.to_owned())),
    };
    Ok(Actions {
        primary: variant("primary")?,
        secondary: variant("secondary")?,
        destructive: variant("destructive")?,
    })
}

fn feedback_text(entries: &BTreeMap<String, Node>) -> Result<Feedback<FeedbackText>, ThemeError> {
    let read = |kind: &str| -> Result<FeedbackText, ThemeError> {
        let kind_entries = record(entries, &[kind])?;
        Ok(FeedbackText {
            base: color(kind_entries, "base")?,
            muted: color(kind_entries, "muted")?,
        })
    };
    Ok(Feedback {
        error: read(KINDS[0])?,
        warning: read(KINDS[1])?,
        success: read(KINDS[2])?,
        info: read(KINDS[3])?,
    })
}

fn feedback_background(entries: &BTreeMap<String, Node>) -> Result<Feedback<Rgba>, ThemeError> {
    let read =
        |kind: &str| -> Result<Rgba, ThemeError> { color(record(entries, &[kind])?, "base") };
    Ok(Feedback {
        error: read(KINDS[0])?,
        warning: read(KINDS[1])?,
        success: read(KINDS[2])?,
        info: read(KINDS[3])?,
    })
}

fn read_tokens(root: &BTreeMap<String, Node>) -> Result<Tokens, ThemeError> {
    let text = record(root, &["text"])?;
    let background = record(root, &["background"])?;
    let text_action = match text.get("action") {
        Some(Node::Record(entries)) => actions(entries)?,
        _ => return Err(ThemeError::InvalidValue("text.action".to_owned())),
    };
    let background_action = match background.get("action") {
        Some(Node::Record(entries)) => actions(entries)?,
        _ => return Err(ThemeError::InvalidValue("background.action".to_owned())),
    };
    let text_colors = TextColors {
        base: color(text, "base")?,
        muted: color(text, "muted")?,
        faint: color(text, "faint")?,
        selection: color(text, "selection")?,
        action: text_action,
        formfield: stateful(record(text, &["formfield"])?)?,
        feedback: feedback_text(record(text, &["feedback"])?)?,
    };
    let raised = record(background, &["raised"])?;
    let background_colors = BackgroundColors {
        base: color(background, "base")?,
        selection: color(background, "selection")?,
        raised: Raised {
            base: color(raised, "base")?,
            high: color(raised, "high")?,
            max: color(raised, "max")?,
        },
        action: background_action,
        formfield: stateful(record(background, &["formfield"])?)?,
        feedback: feedback_background(record(background, &["feedback"])?)?,
    };
    let diff = record(root, &["diff"])?;
    let diff_colors = read_diff(diff)?;
    let find = read_find(root, &text_colors, &background_colors)?;
    Ok(Tokens {
        text: text_colors,
        background: background_colors,
        border: color(record(root, &["border"])?, "base")?,
        scrollbar: color(record(root, &["scrollbar"])?, "base")?,
        diff: diff_colors,
        find,
        syntax: read_syntax(record(root, &["syntax"])?)?,
        markdown: read_markdown(record(root, &["markdown"])?)?,
    })
}

fn read_diff(diff: &BTreeMap<String, Node>) -> Result<DiffColors, ThemeError> {
    let text = record(diff, &["text"])?;
    let background = record(diff, &["background"])?;
    let highlight = record(diff, &["highlight"])?;
    let line_number = record(diff, &["lineNumber"])?;
    let line_background = record(line_number, &["background"])?;
    Ok(DiffColors {
        text_added: color(text, "added")?,
        text_removed: color(text, "removed")?,
        text_context: color(text, "context")?,
        text_hunk_header: color(text, "hunkHeader")?,
        added: color(background, "added")?,
        removed: color(background, "removed")?,
        context: color(background, "context")?,
        highlight_added: color(highlight, "added")?,
        highlight_removed: color(highlight, "removed")?,
        line_number_text: color(line_number, "text")?,
        line_number_added: color(line_background, "added")?,
        line_number_removed: color(line_background, "removed")?,
    })
}

/// Find colours default to the focused action and the highest raised surface, as the TypeScript code does.
fn read_find(
    root: &BTreeMap<String, Node>,
    text: &TextColors,
    background: &BackgroundColors,
) -> Result<FindColors, ThemeError> {
    let find = match root.get("find") {
        Some(Node::Record(entries)) => Some(entries),
        _ => None,
    };
    let find_text = find.and_then(|entries| match entries.get("text") {
        Some(Node::Record(text)) => Some(text),
        _ => None,
    });
    let find_background = find.and_then(|entries| match entries.get("background") {
        Some(Node::Record(background)) => Some(background),
        _ => None,
    });
    let optional = |entries: Option<&BTreeMap<String, Node>>, key: &str| match entries
        .and_then(|map| map.get(key))
    {
        Some(Node::Color(color)) => Some(*color),
        _ => None,
    };
    Ok(FindColors {
        text_current: optional(find_text, "current").unwrap_or(text.action.primary.focused),
        background_match: optional(find_background, "match").unwrap_or(background.raised.max),
        background_current: optional(find_background, "current")
            .unwrap_or(background.action.primary.focused),
    })
}

fn read_syntax(entries: &BTreeMap<String, Node>) -> Result<SyntaxColors, ThemeError> {
    Ok(SyntaxColors {
        comment: color(entries, "comment")?,
        keyword: color(entries, "keyword")?,
        function: color(entries, "function")?,
        variable: color(entries, "variable")?,
        string: color(entries, "string")?,
        number: color(entries, "number")?,
        r#type: color(entries, "type")?,
        operator: color(entries, "operator")?,
        punctuation: color(entries, "punctuation")?,
    })
}

fn read_markdown(entries: &BTreeMap<String, Node>) -> Result<MarkdownColors, ThemeError> {
    Ok(MarkdownColors {
        text: color(entries, "text")?,
        heading: color(entries, "heading")?,
        link: color(entries, "link")?,
        link_text: color(entries, "linkText")?,
        code: color(entries, "code")?,
        block_quote: color(entries, "blockQuote")?,
        emphasis: color(entries, "emphasis")?,
        strong: color(entries, "strong")?,
        horizontal_rule: color(entries, "horizontalRule")?,
        list_item: color(entries, "listItem")?,
        list_enumeration: color(entries, "listEnumeration")?,
        image: color(entries, "image")?,
        image_text: color(entries, "imageText")?,
        code_block: color(entries, "codeBlock")?,
    })
}
