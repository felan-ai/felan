use super::*;
use regex::Regex;
use std::sync::LazyLock;
use url::Url;

fn unique_ids(rows: &Value) -> Result<()> {
    if !unique(arr(rows).iter().map(|i| &i["id"])) {
        return Err(invalid("UI identities must be unique."));
    }
    Ok(())
}
fn find<'a>(rows: &'a Value, id: &Value) -> Option<&'a Value> {
    arr(rows).iter().find(|i| i["id"] == *id)
}
fn validate_values(input: &Value, values: &Value, required: bool) -> Result<()> {
    let fields = &input["fields"];
    if values
        .as_object()
        .is_some_and(|o| o.keys().any(|k| !arr(fields).iter().any(|f| f["id"] == *k)))
    {
        return Err(invalid("UI values contain an undeclared field."));
    }
    for f in arr(fields) {
        let id = s(&f["id"]);
        let Some(v) = values.get(id) else {
            if required && f["required"] == true {
                return Err(invalid(format!("UI field {id} is required.")));
            }
            continue;
        };
        match s(&f["kind"]) {
            "string"
                if v.as_str()
                    .is_none_or(|s| s.len() as f64 > n(&f["maxLength"])) =>
            {
                return Err(invalid("Invalid UI string value."));
            }
            "boolean" if !v.is_boolean() => return Err(invalid("Invalid UI boolean value.")),
            "number" if !v.is_number() || n(v) < n(&f["minimum"]) || n(v) > n(&f["maximum"]) => {
                return Err(invalid("Invalid UI numeric value."));
            }
            "enum" if !v.is_string() || find(&f["options"], v).is_none() => {
                return Err(invalid("Invalid UI option."));
            }
            "multi_select"
                if v.as_array().is_none_or(|a| {
                    a.len() as f64 > n(&f["maxSelections"])
                        || !unique(a)
                        || a.iter().any(|v| find(&f["options"], v).is_none())
                }) =>
            {
                return Err(invalid("Invalid UI selections."));
            }
            _ => {}
        }
    }
    Ok(())
}
fn validate_input(input: &Value) -> Result<()> {
    unique_ids(&input["fields"])?;
    for f in arr(&input["fields"]) {
        if f["kind"] == "number" && n(&f["minimum"]) > n(&f["maximum"]) {
            return Err(invalid("Invalid UI numeric range."));
        }
        if matches!(s(&f["kind"]), "enum" | "multi_select") {
            unique_ids(&f["options"])?;
            if f["kind"] == "multi_select"
                && n(&f["maxSelections"]) > arr(&f["options"]).len() as f64
            {
                return Err(invalid("Invalid UI selection bound."));
            }
        }
    }
    if let Some(defaults) = input.get("defaults") {
        validate_values(input, defaults, false)?
    }
    Ok(())
}
fn validate_actions(actions: &Value, items: bool) -> Result<()> {
    unique_ids(actions)?;
    for target in ["element", "item"] {
        if arr(actions)
            .iter()
            .filter(|a| a["target"] == target)
            .count()
            > 16
        {
            return Err(invalid("UI action capacity exceeded."));
        }
    }
    for a in arr(actions) {
        if !items && a["target"] == "item" {
            return Err(invalid("Item actions require a view."));
        }
        if let Some(i) = a.get("input") {
            if a["outcome"] == "cancel" {
                return Err(invalid("Cancel actions cannot collect input."));
            }
            validate_input(i)?
        }
    }
    Ok(())
}
fn url(text: &str, reference: bool) -> Result<()> {
    let what = if reference {
        "UI reference links"
    } else {
        "UI document links"
    };
    let u =
        Url::parse(text).map_err(|_| invalid(format!("{what} must be absolute HTTP(S) URLs.")))?;
    if !matches!(u.scheme(), "http" | "https") {
        return Err(invalid(format!("{what} must use HTTP(S).")));
    }
    Ok(())
}
pub fn validate_ui_markdown(markdown: &Value) -> Result<()> {
    static HTML: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)</?[a-z][^>]*>").unwrap());
    static LINKS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\]\(([^)]+)\)").unwrap());
    let text = markdown
        .as_str()
        .ok_or_else(|| type_error("Cannot read properties of null (reading 'matchAll')"))?;
    if HTML.is_match(text) {
        return Err(invalid("UI documents cannot contain raw HTML."));
    }
    for m in LINKS.captures_iter(text) {
        url(&m[1], false)?
    }
    Ok(())
}
fn markdown_check(v: &Value) -> Result<()> {
    validate_ui_markdown(v)?;
    let mut in_label = false;
    let mut chars = s(v).chars().peekable();
    let whitespace = |c: char| c == '\u{feff}' || c.is_whitespace() && c != '\u{85}';
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            '[' => in_label = true,
            ']' => {
                let def = in_label && chars.next_if_eq(&':').is_some();
                in_label = false;
                if def {
                    while chars.next_if(|c| whitespace(*c)).is_some() {}
                    let mut link = String::new();
                    while let Some(c) = chars.next_if(|c| !whitespace(*c)) {
                        link.push(c)
                    }
                    if !link.is_empty() {
                        url(&link, true)?
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}
fn hint(v: &Value) -> Result<()> {
    if let Some(data) = v["hint"].get("data") {
        assert_json(data, Some(limits::UI_HINT_BYTES as f64))?
    }
    Ok(())
}
pub fn parse_ui_form(v: &Value) -> Result<Value> {
    let f = parse_named("UiFormSchema", v)?;
    hint(&f)?;
    validate_input(&f["input"])?;
    validate_actions(&f["actions"], false)?;
    if arr(&f["actions"]).iter().any(|a| a.get("input").is_some()) {
        return Err(invalid("Form actions use the form input."));
    }
    if let Some(m) = f.get("markdown") {
        markdown_check(m)?
    }
    Ok(f)
}
pub fn validate_ui_form_answer(form: &Value, v: &Value) -> Result<Value> {
    let f = parse_ui_form(form)?;
    let a = parse_named("UiFormAnswerSchema", v)?;
    let action = find(&f["actions"], &a["actionId"])
        .filter(|ac| ac["outcome"] == a["outcome"])
        .ok_or_else(|| invalid("UI form action or outcome mismatch."))?;
    if action["outcome"] == "cancel" {
        if a["values"].as_object().is_some_and(|v| !v.is_empty()) {
            return Err(invalid("Cancel actions cannot submit values."));
        }
    } else {
        validate_values(&f["input"], &a["values"], true)?
    }
    Ok(a)
}
fn iso_date(text: &str) -> bool {
    static ISO: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}\.[0-9]{3}Z$").unwrap()
    });
    if !ISO.is_match(text) {
        return false;
    }
    let num = |a, b| text[a..b].parse::<u32>().unwrap_or_default();
    let y = num(0, 4);
    let d = num(8, 10);
    let days = match num(5, 7) {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            28 + u32::from(y.is_multiple_of(4) && (!y.is_multiple_of(100) || y.is_multiple_of(400)))
        }
        _ => 0,
    };
    (1..=days).contains(&d) && num(11, 13) < 24 && num(14, 16) < 60 && num(17, 19) < 60
}
pub fn parse_ui_presentation(v: &Value) -> Result<Value> {
    let r = parse_named("UiPresentationSchema", v)?;
    hint(&r)?;
    if r["kind"] == "status" {
        return Ok(r);
    }
    validate_actions(&r["actions"], r["kind"] == "view")?;
    if r["kind"] == "document" {
        markdown_check(&r["markdown"])?
    }
    if r["kind"] == "view" {
        unique_ids(&r["fields"])?;
        unique_ids(&r["items"])?;
        for i in arr(&r["items"]) {
            if let Some(values) = i["values"].as_object() {
                for (k, v) in values {
                    let f = find(&r["fields"], &json!(k));
                    if !match f.map(|f| s(&f["valueKind"])) {
                        Some("text") => v.is_string(),
                        Some("number") => v.is_number(),
                        Some("boolean") => v.is_boolean(),
                        Some("date") => iso_date(s(v)),
                        _ => false,
                    } {
                        return Err(invalid("UI view values must match declared field kinds."));
                    }
                }
            }
        }
        let navigation = |id: &Value| {
            find(&r["actions"], id)
                .filter(|a| a["target"] == "element" && a["outcome"] == "submit")
                .ok_or_else(|| invalid("Invalid UI navigation action."))
        };
        let query = r.get("query");
        if let Some(q) = query {
            validate_values(&navigation(&q["actionId"])?["input"], &q["values"], false)?
        }
        let prev = r["paging"].get("previousActionId");
        let next = r["paging"].get("nextActionId");
        if r.get("paging").is_some() && prev.is_none() && next.is_none() {
            return Err(invalid("UI paging must declare a navigation action."));
        }
        if !unique(
            [query.and_then(|q| q.get("actionId")), prev, next]
                .into_iter()
                .flatten(),
        ) {
            return Err(invalid("UI identities must be unique."));
        }
        for id in [prev, next].into_iter().flatten() {
            if !arr(&navigation(id)?["input"]["fields"]).is_empty() {
                return Err(invalid("UI paging actions cannot require client input."));
            }
        }
    }
    Ok(r)
}
pub fn validate_ui_action(source: &Value, v: &Value) -> Result<Value> {
    let r = parse_ui_presentation(source)?;
    let req = parse_named("UiActionRequestSchema", v)?;
    if r["kind"] == "status" {
        return Err(invalid("Status items have no actions."));
    }
    let a = find(&r["actions"], &req["actionId"])
        .filter(|_| r["id"] == req["elementId"] && r["revision"] == req["revision"])
        .ok_or_else(|| {
            ProtocolValidationError::new(
                json!("stale_request"),
                "UI action is undeclared or its element revision is stale.",
            )
        })?;
    if a["outcome"] != req["outcome"] {
        return Err(invalid("UI action outcome mismatch."));
    }
    if a["target"] == "item" {
        if r["kind"] != "view" || find(&r["items"], &req["itemId"]).is_none() {
            return Err(invalid("UI action item is not in the current view."));
        }
    } else if req.get("itemId").is_some() {
        return Err(invalid("Element actions cannot target an item."));
    }
    validate_values(&a["input"], &req["values"], true)?;
    Ok(req)
}
